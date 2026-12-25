//! 各级可行选项与特征。可行性只依据本人观测，对方缺货由对方拒绝。

use super::view::{Near, View};
use super::*;
use crate::staged::{Candidate, Features, Menu, WIDTH};

pub const STAGE_REPLY: u8 = 0;
pub const STAGE_KIND: u8 = 1;
const STAGE_PLACE: u8 = 2;
const STAGE_EAT: u8 = 3;
const STAGE_PARTNER: u8 = 4;
const STAGE_GIVE: u8 = 5;
const STAGE_GIVE_COUNT: u8 = 6;
const STAGE_ASK: u8 = 7;
const STAGE_ASK_COUNT: u8 = 8;
const STAGE_MAKE: u8 = 9;
const STAGE_POOL: u8 = 10;
const STAGE_POOL_COUNT: u8 = 11;
const STAGE_DROP: u8 = 12;

pub const REST: u8 = 0;
pub const GATHER: u8 = 1;
pub const MOVE: u8 = 2;
pub const CONSUME: u8 = 3;
pub const QUOTE: u8 = 4;
pub const MAKE: u8 = 5;
pub const POOL: u8 = 6;
pub const DROP: u8 = 7;
/// 一次最多丢弃的件数。
pub const DROP_COUNT: u32 = 4;
pub const KIND_NAMES: [&str; 8] =
    ["休息", "采集", "移动", "消费", "报价", "制作", "共同库存", "丢弃"];

/// 共同库存操作：邀请第 k 个近处的人、存入 g、取出 g、退出。
pub const INVITE: u8 = 0;
pub const DEPOSIT: u8 = 4;
pub const WITHDRAW: u8 = 9;
pub const LEAVE: u8 = 14;

/// 特征块大小。每块对应一个模板，块内按混合进制编号。
const BLOCKS: [u32; 43] = [
    // 0～6 类型
    8 * 16,
    8 * 16,
    8 * 16,
    8 * 45,
    8 * 96,
    8 * 216,
    8 * 80,
    // 7～13 去处
    6 * 16,
    6 * 16,
    6 * 12,
    6 * 27,
    6 * 20,
    6 * 16,
    6 * 16,
    // 14～15 消费
    2 * 16,
    2 * 16,
    // 16～18 报价对象
    32,
    9,
    64,
    // 19～22 交出
    5 * 4,
    5 * 16,
    5 * 32,
    5 * 16,
    // 23 交出数量
    4 * 20,
    // 24～27 索取
    50,
    5 * 16,
    5 * 16,
    15,
    // 28～29 索取数量
    400,
    4 * 15,
    // 30～33 回应：忽略、条款、所得与需求、所得与存货
    16,
    400,
    5 * 16,
    5 * 16,
    // 34 邀请
    9,
    // 35～37 制作
    5 * 16,
    5 * 27,
    5 * 24,
    // 38～39 共同库存
    15 * 16,
    15 * 16,
    // 40～42 丢弃
    5 * 4,
    5 * 16,
    5 * 16,
];
const POOL_COUNT: u32 = 4 * 2 * 4;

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
pub(super) const FEATURES: usize = (OFFSETS[BLOCKS.len()] + POOL_COUNT) as usize;

/// `parts` 为（取值, 进制），进制之积必须等于块大小。
fn f(block: usize, parts: &[(u32, u32)]) -> u32 {
    let (mut id, mut size) = (0, 1);
    for &(v, n) in parts {
        assert!(v < n, "特征块 {block} 的取值 {v} 超出 {n}");
        id = id * n + v;
        size *= n;
    }
    let end = if block < BLOCKS.len() { BLOCKS[block] } else { POOL_COUNT };
    debug_assert_eq!(size, end, "特征块 {block}");
    OFFSETS[block] + id
}

/// 0、1、2～3、4 以上。
fn amount(n: u32) -> u32 {
    [0, 1, 2, 2][n.min(3) as usize] + u32::from(n > 3)
}

fn away(d: Option<(Pos, u32)>) -> u32 {
    match d.map_or(u32::MAX, |(_, d)| d) {
        0..=1 => 0,
        2..=4 => 1,
        5..=9 => 2,
        _ => 3,
    }
}

/// 反复使用的本人状态分箱。
struct Own {
    needs: u32,
    each: [u32; 2],
    pair: u32,
    held: [u32; 5],
    site: u32,
    bulk: [(u32, u32); 2],
}

impl Own {
    fn new(v: &View) -> Self {
        let each = v.needs.map(|n| (n * 4 / FULL).min(3));
        let held = v.stock.map(amount);
        Self {
            needs: each[0] * 4 + each[1],
            each,
            pair: held[FOOD] * 4 + held[WOOD],
            held,
            site: v.site.map_or(0, |g| u32::from(g) + 1),
            bulk: [(v.stock[STONE].min(2), 3), (v.stock[IRON].min(2), 3)],
        }
    }
}

fn menu(stage: u8, options: impl IntoIterator<Item = (u8, Vec<u32>)>) -> Option<Menu> {
    let options: Vec<Candidate> = options
        .into_iter()
        .map(|(choice, ids)| {
            debug_assert!(ids.len() <= WIDTH);
            Candidate { choice, features: Features::of(&ids) }
        })
        .collect();
    debug_assert!(!options.is_empty() && options.len() <= 32);
    Some(Menu { stage, options })
}

impl Society {
    fn makes(&self, v: &View) -> Vec<u8> {
        let pool = v.pool.filter(|p| p.near).map_or([0; 5], |p| p.stock);
        let can = [
            v.stock[WOOD] >= 1 && v.stock[STONE] >= 2,
            v.wants[0] && v.stock[WOOD] > 0,
            v.wants[1] && v.stock[IRON] > 0,
            v.wants[0] && pool[WOOD] > 0,
            v.wants[1] && pool[IRON] > 0,
        ];
        (0..5).filter(|&m| can[usize::from(m)]).collect()
    }

    fn pool_actions(&self, v: &View) -> Vec<u8> {
        if !self.params.pool {
            return Vec::new();
        }
        let mut all = Vec::new();
        if v.pool.is_none_or(|p| p.members < POOL_MEMBERS) {
            all.extend((0..v.near.len() as u8).map(|k| INVITE + k));
        }
        if let Some(p) = v.pool {
            let room = p.near && p.stock.iter().sum::<u32>() < POOL_CAPACITY;
            let goods = 0..5usize;
            all.extend(
                goods.clone().filter(|&g| room && v.stock[g] > 0).map(|g| DEPOSIT + g as u8),
            );
            all.extend(goods.filter(|&g| v.free > 0 && p.stock[g] > 0).map(|g| WITHDRAW + g as u8));
            all.push(LEAVE);
        }
        all
    }

    fn kinds(&self, v: &View) -> Vec<u8> {
        let gather = v.free > 0 && v.site.is_some_and(|g| usize::from(g) != IRON || v.tool > 0);
        let can = [
            true,
            gather,
            v.places.iter().flatten().any(|(_, d)| *d > 0),
            v.stock[FOOD] + v.stock[WOOD] > 0,
            self.params.trade && !v.near.is_empty() && v.stock.iter().any(|&n| n > 0),
            !self.makes(v).is_empty(),
            !self.pool_actions(v).is_empty(),
            v.stock.iter().any(|&n| n > 0),
        ];
        (0..8).filter(|&k| can[usize::from(k)]).collect()
    }

    pub(super) fn next_menu(&self, v: &View, prefix: &[u8]) -> Option<Menu> {
        let own = Own::new(v);
        let needs = (own.needs, 16);
        let pair = (own.pair, 16);
        let tool = (v.tool, 3);
        let Some((&reply, rest)) = prefix.split_first() else {
            let ignore = std::iter::once((0, vec![f(30, &[needs])]));
            return menu(
                STAGE_REPLY,
                ignore.chain(v.offers.iter().zip(1..).map(|(o, k)| {
                    let ids = match o.proposal.terms {
                        Some(t) => {
                            let got = (u32::from(t.give), 5);
                            let give_count = (u32::from(t.give_count) - 1, 4);
                            let ask_count = (u32::from(t.ask_count) - 1, 4);
                            let terms = [got, give_count, (u32::from(t.ask), 5), ask_count];
                            vec![f(31, &terms), f(32, &[got, needs]), f(33, &[got, pair])]
                        }
                        None => vec![f(34, &[(o.from.last, 3), (o.from.familiar, 3)])],
                    };
                    (k, ids)
                })),
            );
        };
        if reply > 0 && self.params.reply_costs_tick {
            return None;
        }
        let Some((&kind, rest)) = rest.split_first() else {
            let project = u32::from(v.wants[0]) + 2 * u32::from(v.wants[1]);
            let pool = v.pool.map_or(0, |p| if p.near { 2 } else { 1 });
            return menu(
                STAGE_KIND,
                self.kinds(v).into_iter().map(|k| {
                    let c = (u32::from(k), 8);
                    let [stone, iron] = own.bulk;
                    (
                        k,
                        vec![
                            f(0, &[c, needs]),
                            f(1, &[c, (own.each[0], 4), (own.held[FOOD], 4)]),
                            f(2, &[c, (own.each[1], 4), (own.held[WOOD], 4)]),
                            f(3, &[c, (own.site, 5), tool, (v.free.min(8) / 4, 3)]),
                            f(4, &[c, pair, (u32::from(!v.near.is_empty()), 2), (pool, 3)]),
                            f(
                                5,
                                &[
                                    c,
                                    stone,
                                    iron,
                                    (u32::from(v.stock[WOOD] > 0), 2),
                                    (project, 4),
                                    tool,
                                ],
                            ),
                            f(6, &[c, (own.site, 5), pair]),
                        ],
                    )
                }),
            );
        };
        match kind {
            MOVE if rest.is_empty() => {
                let open = (0..6).filter(|&d| v.places[d].is_some_and(|(_, far)| far > 0));
                menu(
                    STAGE_PLACE,
                    open.map(|d| {
                        let c = (d as u32, 6);
                        let far = (away(v.places[d]), 4);
                        let [stone, iron] = own.bulk;
                        (
                            d as u8,
                            vec![
                                f(7, &[c, needs]),
                                f(8, &[c, pair]),
                                f(9, &[c, far, tool]),
                                f(10, &[c, stone, iron, tool]),
                                f(11, &[c, (own.site, 5), far]),
                                f(12, &[c, (own.each[0], 4), (own.held[FOOD], 4)]),
                                f(13, &[c, (own.each[1], 4), (own.held[WOOD], 4)]),
                            ],
                        )
                    }),
                )
            }
            CONSUME if rest.is_empty() => menu(
                STAGE_EAT,
                (0..2).filter(|&g| v.stock[g] > 0).map(|g| {
                    let c = (g as u32, 2);
                    (
                        g as u8,
                        vec![f(14, &[c, needs]), f(15, &[c, (own.each[g], 4), (own.held[g], 4)])],
                    )
                }),
            ),
            QUOTE => self.quote_menu(v, &own, rest),
            MAKE if rest.is_empty() => {
                let project = u32::from(v.wants[0]) + 2 * u32::from(v.wants[1]);
                let others = u32::from(v.project.is_some_and(|(_, o)| o));
                let [stone, iron] = own.bulk;
                menu(
                    STAGE_MAKE,
                    self.makes(v).into_iter().map(|m| {
                        let c = (u32::from(m), 5);
                        let state = if v.project.is_none() { 0 } else { 1 + others };
                        (
                            m,
                            vec![
                                f(35, &[c, needs]),
                                f(36, &[c, stone, iron, tool]),
                                f(
                                    37,
                                    &[
                                        c,
                                        (state, 3),
                                        (project, 4),
                                        (u32::from(v.stock[WOOD] > 2), 2),
                                    ],
                                ),
                            ],
                        )
                    }),
                )
            }
            POOL => self.pool_menu(v, &own, rest),
            DROP if rest.is_empty() => menu(
                STAGE_DROP,
                (0..5).filter(|&g| v.stock[g] > 0).map(|g| {
                    let c = (g as u32, 5);
                    (
                        g as u8,
                        vec![f(40, &[c, (own.held[g], 4)]), f(41, &[c, needs]), f(42, &[c, pair])],
                    )
                }),
            ),
            _ => None,
        }
    }

    fn quote_menu(&self, v: &View, own: &Own, rest: &[u8]) -> Option<Menu> {
        let needs = (own.needs, 16);
        let pair = (own.pair, 16);
        let max = u32::from(self.params.max_quantity);
        let Some(&slot) = rest.first() else {
            return menu(
                STAGE_PARTNER,
                v.near.iter().zip(0..).map(|(p, k)| {
                    (
                        k,
                        vec![
                            f(16, &[(p.shows, 32)]),
                            f(17, &[(p.last, 3), (p.familiar, 3)]),
                            f(18, &[(p.shows & 3, 4), pair]),
                        ],
                    )
                }),
            );
        };
        let p: Near = v.near[usize::from(slot)];
        let Some(&give) = rest.get(1) else {
            return menu(
                STAGE_GIVE,
                (0..5).filter(|&g| v.stock[g] > 0).map(|g| {
                    let c = (g as u32, 5);
                    (
                        g as u8,
                        vec![
                            f(19, &[c, (own.held[g], 4)]),
                            f(20, &[c, needs]),
                            f(21, &[c, (p.shows, 32)]),
                            f(22, &[c, pair]),
                        ],
                    )
                }),
            );
        };
        let held = v.stock[usize::from(give)];
        let g = (u32::from(give), 5);
        let Some(&give_count) = rest.get(2) else {
            return menu(
                STAGE_GIVE_COUNT,
                (1..=max.min(held))
                    .map(|n| (n as u8, vec![f(23, &[(n - 1, 4), g, (amount(held), 4)])])),
            );
        };
        let Some(&ask) = rest.get(3) else {
            return menu(
                STAGE_ASK,
                (0..5).filter(|&a| a != give).map(|a| {
                    let c = (u32::from(a), 5);
                    (
                        a,
                        vec![
                            f(24, &[c, g, (p.shows >> a & 1, 2)]),
                            f(25, &[c, needs]),
                            f(26, &[c, pair]),
                            f(27, &[c, (p.last, 3)]),
                        ],
                    )
                }),
            );
        };
        if rest.len() > 4 {
            return None;
        }
        let a = (u32::from(ask), 5);
        menu(
            STAGE_ASK_COUNT,
            (1..=max.min(v.free + u32::from(give_count))).map(|n| {
                let c = (n - 1, 4);
                (
                    n as u8,
                    vec![
                        f(28, &[c, a, g, (u32::from(give_count) - 1, 4)]),
                        f(29, &[c, a, (p.last, 3)]),
                    ],
                )
            }),
        )
    }

    fn pool_menu(&self, v: &View, own: &Own, rest: &[u8]) -> Option<Menu> {
        let stock = v.pool.map_or([0; 5], |p| p.stock);
        let Some(&op) = rest.first() else {
            return menu(
                STAGE_POOL,
                self.pool_actions(v).into_iter().map(|o| {
                    // 邀请的四个位置共用同一编号，只按对方的往来区分
                    let (c, detail) = match o {
                        DEPOSIT..WITHDRAW => {
                            let g = usize::from(o - DEPOSIT);
                            (o, own.held[g] * 4 + amount(stock[g]))
                        }
                        WITHDRAW..LEAVE => {
                            let g = usize::from(o - WITHDRAW);
                            (o, own.held[g] * 4 + amount(stock[g]))
                        }
                        LEAVE => (o, v.pool.map_or(0, |p| p.members.min(4) as u32)),
                        k => {
                            let p = v.near[usize::from(k)];
                            (INVITE, p.last * 3 + p.familiar)
                        }
                    };
                    let c = (u32::from(c), 15);
                    (o, vec![f(38, &[c, (own.needs, 16)]), f(39, &[c, (detail, 16)])])
                }),
            );
        };
        let (put, most) = match op {
            DEPOSIT..WITHDRAW => {
                let room = POOL_CAPACITY - stock.iter().sum::<u32>();
                (1, v.stock[usize::from(op - DEPOSIT)].min(room))
            }
            WITHDRAW..LEAVE => (0, stock[usize::from(op - WITHDRAW)].min(v.free)),
            _ => return None,
        };
        if rest.len() > 1 {
            return None;
        }
        menu(
            STAGE_POOL_COUNT,
            (1..=most.min(4)).map(|n| {
                (n as u8, vec![f(BLOCKS.len(), &[(n - 1, 4), (put, 2), (amount(most), 4)])])
            }),
        )
    }
}
