use emergence_core::society::*;
use emergence_core::staged::{StagedEnvironment, WIDTH};
use emergence_core::{AgentId, PrivateRng, Purpose};
use std::collections::BTreeSet;

fn params() -> SocietyParams {
    SocietyParams {
        agents: 4,
        size: 16,
        speed: 2,
        regional: true,
        decay: 300,
        regrow: 6,
        trade: true,
        max_quantity: 4,
        reply_costs_tick: true,
        joint: true,
        team_advantage: true,
        pool: true,
        pool_term: 0,
        retain: true,
        share_tools: true,
    }
}

/// 所有人站在同一格，按给定存货开局。
fn gathered(p: SocietyParams, stocks: [Stock; 4]) -> Society {
    let mut w = Society::new(p, 1).unwrap();
    let vacant = (0..16).flat_map(|x| (0..16).map(move |y| [x, y]));
    let pos = vacant.into_iter().find(|p| w.sites().iter().all(|s| s.pos != *p)).unwrap();
    for (i, stock) in stocks.into_iter().enumerate() {
        w.residents_mut()[i].pos = pos;
        w.endow(i, stock);
    }
    w.audit().unwrap();
    w
}

/// 未列出的人休息。
fn act(w: &mut Society, plans: &[(usize, &[u8])]) -> Vec<SocietyEvent> {
    let mut all = vec![vec![0, REST]; w.population()];
    for (i, p) in plans {
        all[*i] = p.to_vec();
    }
    let events = w.settle(7, &all).unwrap().events;
    w.audit().unwrap();
    events
}

/// `me` 的近处名单中 `other` 的位置。
fn slot(w: &Society, me: usize, other: u32) -> u8 {
    w.views(7)[me].near.iter().position(|n| n.id == AgentId(other)).unwrap() as u8
}

fn quote(w: &Society, me: usize, other: u32, terms: [u8; 4]) -> Vec<u8> {
    [vec![0, QUOTE, slot(w, me, other)], terms.to_vec()].concat()
}

fn replies(events: &[SocietyEvent]) -> Vec<Reply> {
    let reply = |e: &SocietyEvent| match e {
        SocietyEvent::Answered { reply, .. } => Some(*reply),
        _ => None,
    };
    events.iter().filter_map(reply).collect()
}

fn random_plans(w: &Society, seed: u64) -> Vec<Vec<u8>> {
    let mut rng = PrivateRng::at(seed, Purpose::Policy, w.tick(), 0);
    w.views(seed)
        .iter()
        .map(|v| {
            let mut plan = Vec::new();
            while let Some(m) = w.menu(v, &plan) {
                assert!(!m.options.is_empty() && m.options.len() <= 32);
                for o in &m.options {
                    let ids: BTreeSet<u32> = o.features.active().collect();
                    assert!(ids.iter().all(|&f| (f as usize) < w.features()));
                    assert!(!ids.is_empty() && ids.len() <= WIDTH);
                    assert_eq!(ids.len(), o.features.active().count(), "同一选项的特征不得重复");
                }
                plan.push(m.options[rng.below(m.options.len())].choice);
            }
            plan
        })
        .collect()
}

/// 任意随机动作序列下总账每时段都平，且各种事件都出现过。
#[test]
fn books_balance_under_random_play() {
    let variants: [fn(&mut SocietyParams); 4] = [
        |_| {},
        |p| (p.pool_term, p.retain) = (24, false),
        |p| (p.reply_costs_tick, p.joint) = (false, false),
        |p| (p.regional, p.speed, p.max_quantity) = (false, 1, 1),
    ];
    let mut seen = BTreeSet::new();
    for (k, change) in variants.into_iter().enumerate() {
        let mut p = SocietyParams { agents: 24, ..params() };
        change(&mut p);
        let mut w = Society::new(p, k as u64).unwrap();
        for _ in 0..3_000 {
            let plans = random_plans(&w, k as u64);
            let out = w.settle(k as u64, &plans).unwrap();
            w.audit().unwrap();
            for e in &out.events {
                let text = format!("{e:?}");
                seen.insert(text.split([' ', '(']).next().unwrap().to_owned());
                if let SocietyEvent::Answered { reply, .. } = e {
                    seen.insert(format!("{reply:?}"));
                }
            }
        }
    }
    for name in [
        "Accepted",
        "Declined",
        "Unable",
        "Missed",
        "Conflict",
        "Gathered",
        "Consumed",
        "HandMade",
        "Invested",
        "Completed",
        "Moved",
        "Joined",
        "Left",
        "Dissolved",
        "Collected",
        "Lost",
        "Failed",
        "Dropped",
    ] {
        assert!(seen.contains(name), "从未出现 {name}");
    }
}

/// 他人的数量、需求和工具耐久不影响我的观测；不可行的报价不靠合法性泄露。
#[test]
fn others_private_state_is_invisible() {
    let mut a = gathered(params(), [[4, 0, 0, 0, 0], [0, 1, 0, 0, 0], [0; 5], [0; 5]]);
    let mut b = a.clone();
    b.endow(1, [0, 5, 0, 0, 0]);
    b.residents_mut()[1].needs = [0, 0];
    b.residents_mut()[1].wear = 9;
    assert_eq!(a.views(3)[0], b.views(3)[0]);
    // 对方只有 1 件木材，仍可索取 4 件；对方只是无法成交
    let p = quote(&a, 0, 1, [0, 1, 1, 4]);
    act(&mut a, &[(0, &p)]);
    assert!(a.views(7)[1].offers.is_empty());
    assert_eq!(replies(&act(&mut a, &[])), [Reply::Unable]);
    // 提议人只记得没有成交
    assert!(!a.residents()[0].contacts[&AgentId(1)].agreed);
}

#[test]
fn quote_settles_exactly_once_and_expires() {
    let start = [[4, 0, 0, 0, 0], [0, 4, 0, 0, 0], [0; 5], [0; 5]];
    let mut w = gathered(params(), start);
    let p = quote(&w, 0, 1, [0, 3, 1, 2]);
    act(&mut w, &[(0, &p)]);
    let mut late = w.clone();
    assert_eq!(replies(&act(&mut w, &[(1, &[1])])), [Reply::Accepted]);
    assert_eq!(w.residents()[0].stock, [1, 2, 0, 0, 0]);
    assert_eq!(w.residents()[1].stock, [3, 2, 0, 0, 0]);
    assert!(act(&mut w, &[]).is_empty());

    assert_eq!(replies(&act(&mut late, &[])), [Reply::Declined]);
    assert!(late.views(7)[1].offers.is_empty(), "报价只在下一时段有效");
    assert_eq!(late.residents()[0].stock, start[0]);
}

/// 同一批食物被两笔已同意的交易争用，只成交一笔，另一笔记为系统冲突而非拒绝。
#[test]
fn contested_goods_settle_once() {
    let mut w = gathered(params(), [[4, 0, 0, 0, 0], [0, 1, 0, 0, 0], [0, 1, 0, 0, 0], [0; 5]]);
    let (p, q) = (quote(&w, 0, 1, [0, 4, 1, 1]), quote(&w, 2, 0, [1, 1, 0, 4]));
    act(&mut w, &[(0, &p), (2, &q)]);
    let mut got = replies(&act(&mut w, &[(0, &[1]), (1, &[1])]));
    got.sort_by_key(|r| *r as u8);
    assert_eq!(got, [Reply::Accepted, Reply::Conflict]);
    assert_eq!(w.residents()[0].stock, [0, 1, 0, 0, 0]);
}

const OWN_WOOD: [u8; 3] = [0, MAKE, 1];
const OWN_IRON: [u8; 3] = [0, MAKE, 2];

fn tools(w: &Society) -> Vec<u32> {
    w.residents().iter().map(|r| r.stock[TOOL]).collect()
}

#[test]
fn output_follows_contributions() {
    // 两人各投两件：产出 4 件，每份投入对应 1 件
    let mut w = gathered(params(), [[0, 2, 0, 0, 0], [0, 0, 0, 2, 0], [0; 5], [0; 5]]);
    for _ in 0..2 {
        act(&mut w, &[(0, &OWN_WOOD), (1, &OWN_IRON)]);
    }
    assert_eq!(tools(&w), [2, 2, 0, 0]);
    // 一人投满：只产出 2 件；取消团队优势后多人也是 2 件
    let mut solo = gathered(params(), [[0, 2, 0, 2, 0], [0; 5], [0; 5], [0; 5]]);
    for p in [OWN_WOOD, OWN_WOOD, OWN_IRON, OWN_IRON] {
        act(&mut solo, &[(0, &p)]);
    }
    assert_eq!(tools(&solo), [2, 0, 0, 0]);
    let p = SocietyParams { team_advantage: false, ..params() };
    let mut flat = gathered(p, [[0, 2, 0, 0, 0], [0, 0, 0, 2, 0], [0; 5], [0; 5]]);
    for _ in 0..2 {
        act(&mut flat, &[(0, &OWN_WOOD), (1, &OWN_IRON)]);
    }
    assert_eq!(tools(&flat).iter().sum::<u32>(), 2);
}

#[test]
fn private_projects_reject_others_and_idle_inputs_return() {
    let p = SocietyParams { joint: false, ..params() };
    let mut w = gathered(p, [[0, 1, 0, 0, 0], [0, 0, 0, 1, 0], [0; 5], [0; 5]]);
    act(&mut w, &[(0, &OWN_WOOD)]);
    let view = &w.views(7)[1];
    assert_eq!((view.project, view.wants), (None, [false; 2]));
    assert!(w.menu(view, &[0]).unwrap().options.iter().all(|o| o.choice != MAKE));
    for _ in 0..HOLD {
        act(&mut w, &[]);
    }
    assert!(w.projects().is_empty());
    assert_eq!(w.residents()[0].stock[WOOD], 1);
}

/// 建立 0、1 两人的共同库存。
fn founded(p: SocietyParams, stocks: [Stock; 4]) -> Society {
    let mut w = gathered(p, stocks);
    let invite = [0, POOL, INVITE + slot(&w, 0, 1)];
    act(&mut w, &[(0, &invite)]);
    act(&mut w, &[(1, &[1])]);
    assert_eq!(w.pools()[&0].members, [AgentId(0), AgentId(1)]);
    w
}

#[test]
fn pool_is_shared_and_leaver_takes_nothing() {
    let mut w = founded(params(), [[4, 0, 0, 0, 0], [0; 5], [0; 5], [0; 5]]);
    act(&mut w, &[(0, &[0, POOL, DEPOSIT, 4])]);
    assert_eq!(w.pools()[&0].stock, [4, 0, 0, 0, 0]);
    act(&mut w, &[(1, &[0, POOL, WITHDRAW, 1])]);
    assert_eq!(w.residents()[1].stock, [1, 0, 0, 0, 0]);
    // 外人看不到也动不了
    let outsider = &w.views(7)[2];
    assert_eq!(outsider.pool, None);
    // 存入者退出不带走任何物品，仅剩一人时解散，存货归剩下的人
    act(&mut w, &[(0, &[0, POOL, LEAVE])]);
    assert!(w.pools().is_empty());
    assert_eq!(w.residents()[0].stock[FOOD], 0);
    let waiting = w.parcels().iter().filter(|p| p.owner == AgentId(1)).count() as u32;
    assert_eq!(w.residents()[1].stock[FOOD] + waiting, 4);
}

#[test]
fn pool_output_is_retained_or_distributed() {
    let run = |p: SocietyParams| {
        let mut w = founded(p, [[0, 2, 0, 2, 0], [0; 5], [0; 5], [0; 5]]);
        act(&mut w, &[(0, &[0, POOL, DEPOSIT + WOOD as u8, 2])]);
        act(&mut w, &[(0, &[0, POOL, DEPOSIT + IRON as u8, 2])]);
        for op in [3, 4] {
            act(&mut w, &[(0, &[0, MAKE, op])]);
            act(&mut w, &[(1, &[0, MAKE, op])]);
        }
        w
    };
    let kept = run(params());
    assert_eq!((kept.pools()[&0].stock[TOOL], tools(&kept)), (4, vec![0; 4]));
    // 成员没有自己的工具时可用共同库存的工具，外人不行
    assert_eq!([0, 1, 2].map(|i| kept.views(7)[i].tool), [2, 2, 0]);
    let shared = run(SocietyParams { retain: false, ..params() });
    assert_eq!((shared.pools()[&0].stock[TOOL], tools(&shared).iter().sum()), (0, 4));
}

#[test]
fn fixed_term_pool_dissolves_and_unclaimed_goods_perish() {
    let p = SocietyParams { pool_term: 3, ..params() };
    let mut w = founded(p, [[4, 0, 0, 0, 0], [0; 5], [0; 5], [0; 5]]);
    act(&mut w, &[(0, &[0, POOL, DEPOSIT, 4])]);
    // 两人都走远，无法到场领取
    let far = if w.residents()[0].pos[0] < 8 { [15, 15] } else { [0, 0] };
    for i in [0, 1] {
        w.residents_mut()[i].pos = far;
    }
    act(&mut w, &[]);
    act(&mut w, &[]);
    assert!(w.pools().is_empty());
    let owners: Vec<u32> = w.parcels().iter().map(|p| p.owner.0).collect();
    assert_eq!([0, 1].map(|i| owners.iter().filter(|&&o| o == i).count()), [2, 2]);
    let lost = (0..=HOLD)
        .flat_map(|_| act(&mut w, &[]))
        .filter(|e| matches!(e, SocietyEvent::Lost { .. }))
        .count();
    assert_eq!((lost, w.parcels().len()), (4, 0));
}

#[test]
fn map_depends_only_on_seed_and_regions() {
    let new = |seed| Society::new(SocietyParams { agents: 24, ..params() }, seed).unwrap();
    assert_eq!(new(3), new(3));
    assert_ne!(new(3).sites(), new(4).sites());
    let w = new(3);
    let west = |g: usize| {
        let mut all = w.sites().iter().filter(|s| usize::from(s.good) == g).peekable();
        assert!(all.peek().is_some());
        all.filter(|s| s.pos[0] < 8).count()
    };
    // 25 个点中有 2 个不限位置，其余都在本侧
    assert!(west(FOOD) >= 23 && west(WOOD) <= 2);
}

#[test]
fn illegal_plans_change_nothing() {
    let mut w = gathered(params(), [[0; 5]; 4]);
    let before = w.clone();
    for bad in [vec![0, CONSUME, 0], vec![0, MOVE], vec![0], vec![1], vec![0, REST, 0]] {
        let mut plans = vec![vec![0, REST]; 4];
        plans[2] = bad;
        assert!(w.settle(7, &plans).is_err());
        assert!(w == before);
    }
}
