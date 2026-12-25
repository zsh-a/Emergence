//! 四级选择：答复来访者、本轮做什么、给出什么、要什么。

use super::*;
use crate::staged::{Candidate, Features, Menu};

pub const STAGE_REPLY: u8 = 0;
pub const STAGE_ACT: u8 = 1;
pub const STAGE_GIVE: u8 = 2;
pub const STAGE_ASK: u8 = 3;

pub const WAIT: u8 = 0;
pub const PRODUCE: u8 = 1;
/// VISIT + k：拜访名单中第 k 个人。
pub const VISIT: u8 = 2;

/// 携带组合：空、单件 4 种、两件 10 种。
const STOCKS: u32 = 15;
const HUNGER: u32 = 4;

const BLOCKS: [u32; 16] = [
    // 0～3 答复：忽略、所得×所付×饥饿、携带×所得×所付、来访者
    STOCKS * HUNGER,
    16 * HUNGER,
    STOCKS * 16,
    3 * 3 * 4,
    // 4～7 行动：总体、拜访时的展示、往来、对方要过我手里的东西
    3 * STOCKS * HUNGER,
    STOCKS * 16,
    5 * 3,
    3 * 16 * HUNGER,
    // 8～11 给出
    4 * STOCKS,
    4 * 16,
    4 * 3 * 3,
    4 * HUNGER,
    // 12～15 索取
    16 * HUNGER,
    4 * STOCKS,
    16 * 3,
    4 * 16,
];

const fn offsets() -> [u32; BLOCKS.len() + 1] {
    let mut at = [1; BLOCKS.len() + 1];
    let mut i = 0;
    while i < BLOCKS.len() {
        at[i + 1] = at[i] + BLOCKS[i];
        i += 1;
    }
    at
}
const OFFSETS: [u32; BLOCKS.len() + 1] = offsets();
pub(super) const FEATURES: usize = OFFSETS[BLOCKS.len()] as usize;

fn f(block: usize, parts: &[(u32, u32)]) -> u32 {
    let (mut id, mut size) = (0, 1);
    for &(v, n) in parts {
        assert!(v < n, "特征块 {block} 的取值 {v} 超出 {n}");
        id = id * n + v;
        size *= n;
    }
    debug_assert_eq!(size, BLOCKS[block], "特征块 {block}");
    OFFSETS[block] + id
}

fn stock(goods: &[u8; 4]) -> u32 {
    let held: Vec<u32> = (0..4).flat_map(|g| (0..goods[g as usize]).map(move |_| g)).collect();
    match held[..] {
        [] => 0,
        [a] => 1 + a,
        // a ≤ b：按 (0,0)(0,1)…(3,3) 排列
        [a, b, ..] => 5 + a * 4 - a * a.saturating_sub(1) / 2 + b - a,
    }
}

fn hunger(satiety: u32) -> u32 {
    match satiety {
        0 => 0,
        1..=3 => 1,
        4..=7 => 2,
        _ => 3,
    }
}

fn last(note: &Note) -> u32 {
    note.agreed.map_or(0, |a| if a { 1 } else { 2 })
}

/// 没有往来、上次成交、连续落空 1 次、2～3 次、更多。
fn record(note: &Note) -> u32 {
    match (note.agreed, note.misses) {
        (None, _) => 0,
        (_, 0) => 1,
        (_, 1) => 2,
        (_, 2..=3) => 3,
        _ => 4,
    }
}

fn familiar(note: &Note) -> u32 {
    note.deals.min(4).div_ceil(3)
}

/// 他对物品 g 的态度：未知、要过、拒过。
pub(super) fn attitude(note: &Note, good: u8) -> u32 {
    u32::from(note.wanted >> good & 1) + 2 * u32::from(note.refused >> good & 1)
}

/// 假定所选答复成交后的携带物，后续选择以此为准。
pub(super) fn after_reply(v: &View, reply: u8) -> [u8; 4] {
    let mut goods = v.goods;
    if let Some(k) = reply.checked_sub(1) {
        let o = &v.visitors[usize::from(k)];
        goods[usize::from(o.ask)] -= 1;
        goods[usize::from(o.give)] += 1;
    }
    goods
}

fn menu(stage: u8, options: impl IntoIterator<Item = (u8, Vec<u32>)>) -> Option<Menu> {
    let options: Vec<Candidate> = options
        .into_iter()
        .map(|(choice, ids)| Candidate { choice, features: Features::of(&ids) })
        .collect();
    Some(Menu { stage, options })
}

/// 能否用 `goods` 中的某件换到对方展示的另一种。
fn can_offer(goods: &[u8; 4], shows: u8) -> bool {
    let mine = mask(goods);
    (0..4).any(|g| mine >> g & 1 == 1 && shows & !(1 << g) != 0)
}

pub(super) fn next(v: &View, prefix: &[u8]) -> Option<Menu> {
    let need = (hunger(v.satiety), HUNGER);
    let Some(&reply) = prefix.first() else {
        let ignore = (0, vec![f(0, &[(stock(&v.goods), STOCKS), need])]);
        let accept = v.visitors.iter().zip(1..).map(|(o, k)| {
            let (got, paid) = ((u32::from(o.give), 4), (u32::from(o.ask), 4));
            let n = &o.person.note;
            (
                k,
                vec![
                    f(1, &[got, paid, need]),
                    f(2, &[(stock(&v.goods), STOCKS), got, paid]),
                    f(3, &[(last(n), 3), (familiar(n), 3), got]),
                ],
            )
        });
        return menu(STAGE_REPLY, std::iter::once(ignore).chain(accept));
    };
    if reply > 0 && v.reply_costs_round {
        return None;
    }
    let goods = after_reply(v, reply);
    let held = (stock(&goods), STOCKS);
    let Some(&act) = prefix.get(1) else {
        let mut options = vec![(WAIT, vec![f(4, &[(0, 3), held, need])])];
        if v.free > 0 {
            options.push((PRODUCE, vec![f(4, &[(1, 3), held, need])]));
        }
        for (p, k) in v.people.iter().zip(VISIT..) {
            if can_offer(&goods, p.shows) {
                let shows = (u32::from(p.shows), 16);
                // 他要过我手里的东西、我手里的他全拒过、或不清楚
                let mine = mask(&goods);
                let hope = match (p.note.wanted & mine, mine & !p.note.refused) {
                    (0, 0) => 2,
                    (0, _) => 0,
                    _ => 1,
                };
                options.push((
                    k,
                    vec![
                        f(4, &[(2, 3), held, need]),
                        f(5, &[held, shows]),
                        f(6, &[(record(&p.note), 5), (familiar(&p.note), 3)]),
                        f(7, &[(hope, 3), shows, need]),
                    ],
                ));
            }
        }
        return menu(STAGE_ACT, options);
    };
    if act < VISIT {
        return None;
    }
    let p = &v.people[usize::from(act - VISIT)];
    let shows = (u32::from(p.shows), 16);
    let Some(&give) = prefix.get(2) else {
        let fits = |g: &u8| goods[usize::from(*g)] > 0 && p.shows & !(1 << g) != 0;
        return menu(
            STAGE_GIVE,
            (0..4).filter(fits).map(|g| {
                let c = (u32::from(g), 4);
                let known = (attitude(&p.note, g), 3);
                (
                    g,
                    vec![
                        f(8, &[c, held]),
                        f(9, &[c, shows]),
                        f(10, &[c, known, (familiar(&p.note), 3)]),
                        f(11, &[c, need]),
                    ],
                )
            }),
        );
    };
    if prefix.len() > 3 {
        return None;
    }
    let g = (u32::from(give), 4);
    let known = (attitude(&p.note, give), 3);
    menu(
        STAGE_ASK,
        (0..4).filter(|&a| a != give && p.shows >> a & 1 == 1).map(|a| {
            let c = (u32::from(a), 4);
            (
                a,
                vec![
                    f(12, &[c, g, need]),
                    f(13, &[c, held]),
                    f(14, &[c, g, known]),
                    f(15, &[c, shows]),
                ],
            )
        }),
    )
}

pub(super) fn validate(views: &[View], plans: &[Vec<u8>]) -> Result<(), String> {
    if views.len() != plans.len() {
        return Err(format!("应有 {} 个动作，收到 {}", views.len(), plans.len()));
    }
    for (v, plan) in views.iter().zip(plans) {
        for i in 0..=plan.len() {
            let fits = match (next(v, &plan[..i]), plan.get(i)) {
                (Some(m), Some(c)) => m.options.iter().any(|o| o.choice == *c),
                (None, None) => true,
                _ => false,
            };
            if !fits {
                return Err(format!("居民 {} 的动作 {plan:?} 在第 {i} 级不合法", v.agent));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_codes_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for a in 0..4 {
            for b in a..4 {
                let mut goods = [0u8; 4];
                goods[a] += 1;
                goods[b] += 1;
                seen.insert(stock(&goods));
            }
            let mut one = [0u8; 4];
            one[a] = 1;
            seen.insert(stock(&one));
        }
        seen.insert(stock(&[0; 4]));
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), (0..STOCKS).collect::<Vec<_>>());
    }
}
