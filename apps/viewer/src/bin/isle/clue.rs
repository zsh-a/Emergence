//! 一个居民吃饭的线索：食物从哪来、那里现在怎样、走了多远。只说记录里有的事，不替玩家下结论。

use crate::hand::stalk;
use crate::land;
use crate::record::{Deed, Event, HUNGRY, Record};
use crate::ui::{INK, PAPER, text};
use bevy::prelude::Vec3;
use bevy_egui::egui::{Align2, FontId, Pos2, Rect, Ui, vec2};

/// 往回看多少个时段。
const SPAN: usize = 60;
/// 这么近的几处采麦地并成一处，免得标签叠在一起。
const NEAR: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Gathered,
    Traded,
}

/// 得到食物的一处地方。
#[derive(Debug, PartialEq)]
struct Place {
    pos: [u8; 2],
    way: Way,
    count: u32,
}

fn steps(a: [u8; 2], b: [u8; 2]) -> u32 {
    u32::from(a[0].abs_diff(b[0])) + u32::from(a[1].abs_diff(b[1]))
}

/// `t` 时段得到食物的事：在哪里、怎么来的、几件。
fn got(record: &Record, me: usize, t: usize) -> impl Iterator<Item = Place> + '_ {
    let frame = &record.frames[t];
    frame.events.iter().filter_map(move |e| {
        let (pos, way, count) = match *e {
            Event::Gathered { agent, good: 0, count } if agent == me => {
                (frame.people[me], Way::Gathered, count)
            }
            Event::Traded { from, ask: (0, n), pos, .. } if from == me => (pos, Way::Traded, n),
            Event::Traded { to, give: (0, n), pos, .. } if to == me => (pos, Way::Traded, n),
            _ => return None,
        };
        Some(Place { pos, way, count })
    })
}

/// 某格此刻的麦：没有麦田时为空。
fn wheat(record: &Record, pos: [u8; 2], t: usize) -> Option<usize> {
    let here = |i: &usize| {
        let s = &record.sites[*i];
        s.good == 0 && s.pos == pos && s.alive(t)
    };
    (0..record.sites.len()).find(here).map(|i| record.left(i, t))
}

/// 面板里的几行字。
pub fn lines(record: &Record, me: usize, shown: usize) -> Vec<String> {
    let first = (shown + 1).saturating_sub(SPAN).max(1);
    let span = shown + 1 - first;
    let here = record.frames[shown].people[me];
    let starved = |t: usize| record.frames[t].needs[me][0] < HUNGRY;
    let mut out = Vec::new();

    let streak = (0..=shown).rev().take_while(|&t| starved(t)).count();
    let total = (first..=shown).filter(|&t| starved(t)).count();
    out.push(match streak {
        0 if total == 0 => format!("最近 {span} 个时段都没有挨饿"),
        0 => format!("此刻不饿，最近 {span} 个时段里饿了 {total} 个"),
        n => format!("已经连续饿了 {n} 个时段"),
    });

    let mut sum = [0; 2];
    (first..=shown).flat_map(|t| got(record, me, t)).for_each(|p| sum[p.way as usize] += p.count);
    let drawn: i32 = record.frames[first..=shown]
        .iter()
        .flat_map(|f| &f.events)
        .map(|e| match *e {
            Event::Moved { agent, good: 0, count } if agent == me && count < 0 => -count,
            _ => 0,
        })
        .sum();
    let ways = [("自己采", sum[0]), ("换来", sum[1]), ("从共同库存取", drawn as u32)];
    let ways: Vec<_> =
        ways.iter().filter(|w| w.1 > 0).map(|(way, n)| format!("{way} {n} 件")).collect();
    out.push(if ways.is_empty() {
        format!("最近 {span} 个时段没弄到食物")
    } else {
        format!("最近 {span} 个时段的食物：{}", ways.join("，"))
    });

    let last = (1..=shown)
        .rev()
        .find_map(|t| got(record, me, t).find(|p| p.way == Way::Gathered).map(|p| (t, p.pos)));
    out.push(match last {
        None => "记录里还没有采过麦".into(),
        Some((t, pos)) => {
            let now = match wheat(record, pos, shown) {
                None => "那里已经枯了",
                Some(0) => "那里现在采空了",
                Some(_) => "那里还有麦",
            };
            let when = match shown - t {
                0 => "刚刚".into(),
                n => format!("{n} 个时段前"),
            };
            format!("{when}采过麦，离这里 {} 步，{now}", steps(here, pos))
        }
    });

    let ripe = (0..record.sites.len()).filter(|&i| record.sites[i].good == 0);
    let ripe =
        ripe.filter(|&i| record.left(i, shown) > 0).map(|i| steps(here, record.sites[i].pos));
    out.push(match ripe.min() {
        None => "岛上此刻没有可采的麦".into(),
        Some(0) => "脚下就有可采的麦".into(),
        Some(n) => format!("离最近的、有麦可采的地方 {n} 步"),
    });
    let people = |t: usize| record.frames[t].people[me];
    let walked: u32 = (first..=shown).map(|t| steps(people(t - 1), people(t))).sum();
    out.push(format!("最近 {span} 个时段共走了 {walked} 步"));
    out
}

/// 最近得到食物的地方，相近的并在采得最多的那格。
fn places(record: &Record, me: usize, shown: usize) -> Vec<Place> {
    let first = (shown + 1).saturating_sub(SPAN).max(1);
    let mut all: Vec<Place> = Vec::new();
    for p in (first..=shown).flat_map(|t| got(record, me, t)) {
        match all.iter_mut().find(|q| (q.pos, q.way) == (p.pos, p.way)) {
            Some(q) => q.count += p.count,
            None => all.push(p),
        }
    }
    all.sort_by_key(|p| std::cmp::Reverse(p.count));
    // 还在的与已经枯了的不能混为一处
    let gone = |p: &Place| wheat(record, p.pos, shown).is_none();
    let mut out: Vec<Place> = Vec::new();
    for p in all {
        let same = |q: &&mut Place| {
            q.way == p.way
                && steps(q.pos, p.pos) <= NEAR
                && (p.way == Way::Traded || gone(q) == gone(&p))
        };
        match out.iter_mut().find(same) {
            Some(q) => q.count += p.count,
            None => out.push(p),
        }
    }
    out
}

/// 在岛上标出这个人最近从哪里得到食物。
pub fn marks(
    ui: &Ui,
    record: &Record,
    me: usize,
    shown: usize,
    project: &impl Fn(Vec3) -> Option<Pos2>,
) {
    let mut taken: Vec<Rect> = Vec::new();
    for p in places(record, me, shown) {
        let ground = land::on(f32::from(p.pos[0]), f32::from(p.pos[1]));
        let Some(foot) = project(ground + Vec3::Y * 0.1) else { continue };
        let (deed, words) = match p.way {
            Way::Traded => (None, format!("换来 {} 件", p.count)),
            Way::Gathered if wheat(record, p.pos, shown).is_none() => {
                (Some(Deed::Wither), format!("采过 {} 件，已枯", p.count))
            }
            Way::Gathered => (Some(Deed::Sow), format!("采了 {} 件", p.count)),
        };
        let galley = ui.painter().layout_no_wrap(words, FontId::proportional(14.0), INK);
        let icon = if deed.is_some() { 32.0 } else { 0.0 };
        let size = galley.size() + vec2(20.0 + icon, 12.0);
        let mut r = Rect::from_center_size(foot + vec2(0.0, 30.0), size);
        while taken.iter().any(|t| t.expand(3.0).intersects(r)) {
            r = r.translate(vec2(0.0, 8.0));
        }
        taken.push(r);
        ui.painter().line_segment([foot, r.center_top()], (2.0, PAPER));
        ui.painter().circle_filled(foot, 4.0, PAPER);
        ui.painter().rect_filled(r, 8.0, PAPER);
        if let Some(deed) = deed {
            stalk(ui, r.left_center() + vec2(18.0, 1.0), deed);
        }
        let at = r.right_center() - vec2(10.0, 0.0);
        text(ui, at, Align2::RIGHT_CENTER, galley.text(), 14.0, INK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::tests::sample;

    /// 0 号居民一直站在 [5, 5]，那里有一格麦田。
    fn quiet() -> Record {
        let mut r = sample();
        r.sites.retain(|s| s.good != 0);
        r.sites[0].good = 0;
        r.sites[0].pos = [5, 5];
        for f in &mut r.frames {
            f.events.clear();
            f.people[0] = [5, 5];
            f.needs[0] = [50, 50];
            f.sites = vec![3; r.sites.len()];
        }
        r
    }

    #[test]
    fn clues_follow_the_record() {
        let mut r = quiet();
        r.frames[70].events.push(Event::Gathered { agent: 0, good: 0, count: 2 });
        r.frames[80].events.push(Event::Moved { agent: 0, good: 0, count: -1 });
        r.frames[85].events.push(Event::Traded {
            from: 3,
            to: 0,
            give: (0, 2),
            ask: (1, 1),
            pos: [9, 9],
        });
        // 别人的事不算
        r.frames[86].events.push(Event::Gathered { agent: 1, good: 0, count: 5 });
        r.sites[0].until = 90;
        for f in &mut r.frames[95..=100] {
            f.needs[0][0] = 5;
            f.people[0] = [7, 5];
        }
        let got = lines(&r, 0, 100);
        assert_eq!(got[0], "已经连续饿了 6 个时段");
        assert_eq!(got[1], "最近 60 个时段的食物：自己采 2 件，换来 2 件，从共同库存取 1 件");
        assert_eq!(got[2], "30 个时段前采过麦，离这里 2 步，那里已经枯了");
        assert_eq!(got[3], "岛上此刻没有可采的麦");
        assert_eq!(got[4], "最近 60 个时段共走了 2 步");
        // 回看时只说那一刻之前的事
        let got = lines(&r, 0, 75);
        assert_eq!(got[0], "最近 60 个时段都没有挨饿");
        assert_eq!(got[2], "5 个时段前采过麦，离这里 0 步，那里还有麦");
        assert_eq!(got[3], "脚下就有可采的麦");
        // 开头没有更早的记录
        assert_eq!(lines(&r, 0, 0).len(), 5);
    }

    #[test]
    fn nearby_harvests_share_one_mark() {
        let mut r = quiet();
        for (t, x) in [(10, 5), (11, 6), (12, 6), (13, 12)] {
            r.frames[t].people[0] = [x, 5];
            r.frames[t].events.push(Event::Gathered { agent: 0, good: 0, count: 1 });
        }
        r.sites[0].until = 0;
        let all = places(&r, 0, 20);
        assert_eq!(
            all.iter().map(|p| (p.pos, p.count)).collect::<Vec<_>>(),
            [([6, 5], 3), ([12, 5], 1)]
        );
    }
}
