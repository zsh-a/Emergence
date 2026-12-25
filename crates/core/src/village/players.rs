//! 模拟玩家。只使用真人玩家也看得到的局部观测与笔记，用于检验玩法是否有取舍。

use super::menu::{after_reply, attitude};
use super::*;

fn pick(menu: &Menu, fits: impl Fn(u8) -> bool) -> u32 {
    menu.options.iter().zip(0..).fold(0, |m, (o, i)| m | u32::from(fits(o.choice)) << i)
}

/// 得分最高的选项，并列时都保留。
fn best(menu: &Menu, score: impl Fn(u8) -> i32) -> u32 {
    let top = menu.options.iter().map(|o| score(o.choice)).max().unwrap_or(0);
    pick(menu, |c| score(c) == top)
}

/// 总是同意：来者不拒；手里有空就生产，否则随便找人换。
pub fn agreeable(_: &View, _: &[u8], menu: &Menu) -> u32 {
    match menu.stage {
        STAGE_REPLY => best(menu, |c| i32::from(c > 0)),
        STAGE_ACT => best(menu, |c| if c == WAIT { 0 } else { 1 + i32::from(c == PRODUCE) }),
        _ => u32::MAX,
    }
}

/// 来者皆拒：自己照常生产和拜访，用于观察居民是否会疏远他。
pub fn refuser(v: &View, prefix: &[u8], menu: &Menu) -> u32 {
    if menu.stage == STAGE_REPLY { pick(menu, |c| c == 0) } else { agreeable(v, prefix, menu) }
}

/// 直来直去：只换自己要吃的，不接受中间物。
pub fn direct(v: &View, _: &[u8], menu: &Menu) -> u32 {
    let shows_target =
        |c: u8| c >= VISIT && v.people[usize::from(c - VISIT)].shows >> v.target & 1 == 1;
    match menu.stage {
        STAGE_REPLY => {
            best(menu, |c| i32::from(c > 0 && v.visitors[usize::from(c) - 1].give == v.target))
        }
        STAGE_ACT => best(menu, |c| match c {
            c if shows_target(c) => 2,
            PRODUCE => 1,
            c => -i32::from(c >= VISIT),
        }),
        STAGE_GIVE => best(menu, |c| i32::from(c != v.target)),
        _ => best(menu, |c| i32::from(c == v.target)),
    }
}

/// 物品对我的用处：能吃最好；其次是有需要物的人要过的；再次是能换到这类中间物的。
fn worth(v: &View) -> [i32; 4] {
    let mut worth = [0; 4];
    let reach = |goal: u8, g: u8| {
        v.notes.values().any(|n| n.had >> goal & 1 == 1 && n.wanted >> g & 1 == 1)
    };
    let steps: Vec<u8> = (0..4).filter(|&g| g != v.target && reach(v.target, g)).collect();
    for g in 0..4u8 {
        worth[usize::from(g)] = if g == v.target {
            9
        } else if steps.contains(&g) {
            6
        } else if steps.iter().any(|&s| reach(s, g)) {
            3
        } else {
            // 自己随时能生产的最不值钱
            i32::from(g != v.supply)
        };
    }
    worth
}

/// 会记笔记：按笔记推断谁要什么，优先走通向需要物的交换。
pub fn careful(v: &View, prefix: &[u8], menu: &Menu) -> u32 {
    let worth = worth(v);
    let gain = |got: u8, paid: u8| worth[usize::from(got)] - worth[usize::from(paid)];
    // 对方要过的更可能成交，拒过的不再尝试
    let chance = |p: &Person, give: u8| match attitude(&p.note, give) {
        0 => 2,
        1 => 6,
        _ => 0,
    };
    // 期望收益；没有好处的交换记为负
    let value = |p: &Person, give: u8, ask: u8| {
        let gain = gain(ask, give);
        if gain > 0 { gain * chance(p, give) } else { -1 }
    };
    let plan = |goods: &[u8; 4], p: &Person| {
        (0..4u8)
            .filter(|&g| goods[usize::from(g)] > 0)
            .flat_map(|g| (0..4u8).map(move |a| (g, a)))
            .filter(|&(g, a)| g != a && p.shows >> a & 1 == 1)
            .map(|(g, a)| (value(p, g, a), g, a))
            .max()
    };
    match menu.stage {
        STAGE_REPLY => best(menu, |c| {
            let Some(k) = c.checked_sub(1) else { return 0 };
            let o = &v.visitors[usize::from(k)];
            gain(o.give, o.ask).max(-1)
        }),
        STAGE_ACT => {
            let goods = after_reply(v, prefix[0]);
            best(menu, |c| match c {
                WAIT => 0,
                PRODUCE => 5,
                c => plan(&goods, &v.people[usize::from(c - VISIT)]).map_or(-1, |(s, ..)| s),
            })
        }
        stage => {
            let goods = after_reply(v, prefix[0]);
            let chosen = plan(&goods, &v.people[usize::from(prefix[1] - VISIT)]);
            let (_, give, ask) = chosen.unwrap_or_default();
            best(menu, |c| i32::from(c == if stage == STAGE_GIVE { give } else { ask }))
        }
    }
}
