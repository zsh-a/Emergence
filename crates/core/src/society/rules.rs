//! 手写参照规则，只作可行性对照，不用于训练。

use super::menu::*;
use super::view::View;
use super::*;
use crate::staged::Menu;

/// 选中给定编号；不可行时返回空掩码，由调用方退回均匀抽样。
fn only(menu: &Menu, wanted: &[u8]) -> u32 {
    menu.options.iter().zip(0..).fold(0, |m, (o, i)| m | u32::from(wanted.contains(&o.choice)) << i)
}

fn first(menu: &Menu, order: &[u8]) -> u32 {
    order.iter().map(|&c| only(menu, &[c])).find(|&m| m != 0).unwrap_or(0)
}

/// 需求低于 70% 且有存货的一项，缺得多的在前。
fn hungry(v: &View) -> Option<u8> {
    let mut goods = [FOOD, WOOD];
    goods.sort_by_key(|&g| v.needs[g]);
    goods.into_iter().find(|&g| v.stock[g] > 0 && v.needs[g] < FULL * 7 / 10).map(|g| g as u8)
}

fn on(v: &View, good: usize) -> bool {
    v.site == Some(good as u8) && v.free > 0
}

/// 自给：缺就吃，否则去采存货较少的一种，每种最多备 5 件。
pub fn autarky(v: &View, _: &[u8], menu: &Menu) -> u32 {
    let scarce = if v.stock[FOOD] <= v.stock[WOOD] { FOOD } else { WOOD };
    // 已在资源点上就先采满，减少往返
    let here = [FOOD, WOOD].into_iter().find(|&g| on(v, g) && v.stock[g] < 5);
    match menu.stage {
        STAGE_REPLY => only(menu, &[0]),
        STAGE_KIND if hungry(v).is_some() => only(menu, &[CONSUME]),
        STAGE_KIND if here.is_some() => only(menu, &[GATHER]),
        STAGE_KIND if v.stock[scarce] < 5 => first(menu, &[MOVE, REST]),
        STAGE_KIND => only(menu, &[REST]),
        _ => first(menu, &[hungry(v).unwrap_or(scarce as u8), scarce as u8]),
    }
}

/// 以物易物：只采较近的一种，攒够后找人以 4 换 4；接受自己缺的一方。
pub fn barter(v: &View, _: &[u8], menu: &Menu) -> u32 {
    let far = |g: usize| v.places[g].map_or(u32::MAX, |(_, d)| d);
    let mine = if far(FOOD) <= far(WOOD) { FOOD } else { WOOD };
    let (much, little) = if v.stock[FOOD] >= v.stock[WOOD] { (FOOD, WOOD) } else { (WOOD, FOOD) };
    let surplus = v.stock[much] >= 5 && v.stock[little] <= 2;
    let match_near = v.near.iter().position(|p| p.shows >> little & 1 == 1);
    match menu.stage {
        STAGE_REPLY => {
            let good = v.offers.iter().position(|o| {
                o.proposal.terms.is_some_and(|t| {
                    let (got, paid) = (usize::from(t.give), usize::from(t.ask));
                    got < 2 && v.stock[got] <= 3 && paid != got && t.give_count >= t.ask_count
                })
            });
            only(menu, &[good.map_or(0, |k| k as u8 + 1)])
        }
        STAGE_KIND if hungry(v).is_some() => only(menu, &[CONSUME]),
        STAGE_KIND if surplus && match_near.is_some() => first(menu, &[QUOTE, REST]),
        STAGE_KIND if v.free > 2 && on(v, mine) && v.stock[mine] < 8 => only(menu, &[GATHER]),
        STAGE_KIND => first(menu, &[MOVE, REST]),
        s => match (s, hungry(v)) {
            // 分级编号见 menu.rs：2 去处，3 消费，4 对象，5 交出，7 索取，其余为数量
            (2, _) if surplus => first(menu, &[little as u8, 4]),
            (2, _) => first(menu, &[mine as u8]),
            (3, Some(g)) => only(menu, &[g]),
            (4, _) => only(menu, &[match_near.unwrap_or(0) as u8]),
            (5, _) => only(menu, &[much as u8]),
            (7, _) => only(menu, &[little as u8]),
            _ => first(menu, &[4, 3, 2, 1]),
        },
    }
}
