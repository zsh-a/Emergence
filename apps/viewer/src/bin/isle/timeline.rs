//! 底部的时间轴。播放记录时是整段的成交次数；世界还在走时，是最近一段的挨饿人数。

use crate::hand;
use crate::record::{Event, Record};
use crate::ui::{CORAL, GOLD, INK, PAPER, blend, text};
use crate::view::{Clock, SPEEDS};
use bevy_egui::egui::{Align2, Color32, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

const BARS: usize = 60;
/// 世界还在走时，时间轴显示最近这么多时段
const SPAN: usize = 240;
/// 每格代表的时段数
const EACH: usize = SPAN / BARS;

struct Axis {
    start: f32,
    span: f32,
    /// （起点, 高度）
    bars: Vec<(f32, f32)>,
    most: f32,
    /// 合作做成工具的时段
    made: Vec<usize>,
}

impl Axis {
    fn new(record: &Record, clock: &Clock) -> Self {
        if clock.live { Self::hunger(record) } else { Self::whole(record) }
    }

    /// 荒年显示整局，平时显示最近一段。
    fn hunger(record: &Record) -> Self {
        let (first, span) = match &record.famine {
            Some(f) => (f.from, f.length),
            None => ((record.last() + 1).saturating_sub(SPAN).next_multiple_of(EACH), SPAN),
        };
        let each = span / BARS;
        let part = |t: usize| t..(t + each).min(record.frames.len());
        let bars = (first..=record.last()).step_by(each);
        Self {
            start: first as f32,
            span: span as f32,
            bars: bars.map(|t| (t as f32, record.hunger(part(t)))).collect(),
            // 平时半数人挨饿即到顶；荒年会饿得更多
            most: record.frames[0].people.len() as f32
                * if record.famine.is_some() { 0.8 } else { 0.5 },
            made: Vec::new(),
        }
    }

    fn whole(record: &Record) -> Self {
        let mut counts = vec![0.0f32; BARS];
        let mut made = Vec::new();
        for (t, f) in record.frames.iter().enumerate().skip(1) {
            for e in &f.events {
                match e {
                    Event::Traded { .. } => counts[(t - 1) * BARS / record.last()] += 1.0,
                    Event::Completed { .. } => made.push(t),
                    _ => {}
                }
            }
        }
        let span = record.last() as f32;
        let most = counts.iter().copied().fold(1.0, f32::max);
        let bars = counts.into_iter().enumerate();
        let bars = bars.map(|(i, n)| (i as f32 * span / BARS as f32, n)).collect();
        Self { start: 0.0, span, bars, most, made }
    }
}

pub fn show(ui: &mut Ui, record: &Record, clock: &mut Clock, front: Color32, day: f32, close: f32) {
    let axis = Axis::new(record, clock);
    let full = ui.max_rect();
    let bar = Rect::from_min_max(
        pos2(full.left() + 24.0, full.bottom() - 118.0),
        pos2(full.right() - 24.0, full.bottom() - 20.0),
    );
    // 挡住穿过控件间隙的点击
    ui.interact(bar, ui.id().with("bar"), Sense::click_and_drag());
    ui.painter().rect_filled(bar, 16.0, PAPER.gamma_multiply(close));
    let front = blend(front, INK, close);
    let day = day.max(close);
    let done = blend(GOLD, INK, day);
    let rest = blend(Color32::from_rgb(124, 141, 184), Color32::from_rgb(63, 127, 130), day);

    let middle = bar.bottom() - 38.0;
    let play = Rect::from_center_size(pos2(bar.left() + 38.0, middle), vec2(44.0, 44.0));
    let name = if clock.playing { "暂停" } else { "播放" };
    let press = ui.interact(play, ui.id().with("play"), Sense::click()).on_hover_text(name);
    ui.painter().circle_filled(play.center(), 22.0, front);
    let ink = blend(INK, PAPER, day);
    let c = play.center();
    if clock.playing {
        for x in [-5.0, 5.0] {
            let r = Rect::from_center_size(c + vec2(x, 0.0), vec2(4.0, 16.0));
            ui.painter().rect_filled(r, 1.0, ink);
        }
    } else {
        let v = [vec2(-5.0, -9.0), vec2(10.0, 0.0), vec2(-5.0, 9.0)].map(|d| c + d);
        ui.painter().add(Shape::convex_polygon(v.to_vec(), ink, Stroke::NONE));
    }
    if press.clicked() {
        clock.toggle();
    }

    let speed = Rect::from_center_size(pos2(bar.right() - 48.0, middle), vec2(76.0, 44.0));
    let press = ui.interact(speed, ui.id().with("speed"), Sense::click());
    if press.hovered() {
        ui.painter().rect_filled(speed, 10.0, front.gamma_multiply(0.12));
    }
    let name = format!("{} 倍速", SPEEDS[clock.speed]);
    text(ui, speed.center(), Align2::CENTER_CENTER, &name, 15.0, front);
    if press.clicked() {
        clock.speed = (clock.speed + 1) % SPEEDS.len();
    }

    let track = Rect::from_min_max(
        pos2(play.right() + 20.0, middle - 22.0),
        pos2(speed.left() - 16.0, middle + 22.0),
    );
    let drag = ui.interact(track, ui.id().with("track"), Sense::click_and_drag());
    if let Some(p) = drag.interact_pointer_pos()
        && (drag.dragged() || drag.clicked())
    {
        clock.set(axis.start + (p.x - track.left()) / track.width() * axis.span);
    }
    let x = |t: f32| track.left() + (t - axis.start) / axis.span * track.width();
    let width = track.width() / BARS as f32;
    for &(t, n) in &axis.bars {
        let left = x(t);
        let tall = 3.0 + (n / axis.most).min(1.0) * 31.0;
        let r = Rect::from_min_max(
            pos2(left, track.bottom() - 7.0 - tall),
            pos2(left + width - 3.0, track.bottom() - 7.0),
        );
        let color = if r.center().x <= x(clock.t) { done } else { rest };
        ui.painter().rect_filled(r, 1.0, color);
    }
    for &t in &axis.made {
        ui.painter().circle_filled(pos2(x(t as f32), track.bottom() + 2.0), 3.5, CORAL);
    }
    for act in record.acts.iter().filter(|a| a.at as f32 >= axis.start) {
        let at = pos2(x(act.at as f32), track.top() - 2.0);
        ui.painter().line_segment([at, pos2(at.x, track.bottom() - 7.0)], Stroke::new(2.0, CORAL));
        ui.painter().circle_filled(at, 13.0, PAPER);
        hand::stalk(ui, at, act.deed);
    }
    if let Some(f) = &record.famine {
        // 平均守在这条线以下就算赢
        let y = track.bottom() - 10.0 - f.line / axis.most * 31.0;
        let ends = [pos2(track.left(), y), pos2(track.right(), y)];
        ui.painter().add(Shape::dashed_line(&ends, Stroke::new(1.5, CORAL), 6.0, 5.0));
    }
    let head = Rect::from_center_size(pos2(x(clock.t), track.center().y), vec2(3.0, 48.0));
    ui.painter().rect_filled(head, 1.5, front);

    let y = bar.top() + 16.0;
    // 荒年一开局就有标记，图例让开
    let mut at = track.left() + if record.famine.is_some() { 22.0 } else { 0.0 };
    for (i, tall) in [5.0, 11.0, 8.0].into_iter().enumerate() {
        let left = at + i as f32 * 5.0;
        let r = Rect::from_min_max(pos2(left, y + 5.0 - tall), pos2(left + 3.0, y + 5.0));
        ui.painter().rect_filled(r, 0.0, front);
    }
    if !clock.live {
        at = text(ui, pos2(at + 20.0, y), Align2::LEFT_CENTER, "成交次数", 13.0, front).right();
        ui.painter().circle_filled(pos2(at + 24.0, y), 4.0, CORAL);
        text(ui, pos2(at + 34.0, y), Align2::LEFT_CENTER, "合作做成工具", 13.0, front);
        return;
    }
    let words =
        if record.famine.is_some() { "挨饿人数，虚线是达标线" } else { "挨饿人数" };
    text(ui, pos2(at + 20.0, y), Align2::LEFT_CENTER, words, 13.0, front);
    if clock.behind() {
        let r = Rect::from_center_size(pos2(track.right() - 44.0, y), vec2(88.0, 28.0));
        let press = ui.interact(r, ui.id().with("now"), Sense::click());
        ui.painter().rect_filled(r, 8.0, front);
        text(ui, r.center(), Align2::CENTER_CENTER, "回到现在", 14.0, ink);
        if press.clicked() {
            clock.now();
            clock.playing = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::tests::sample;
    use crate::ui::install;
    use bevy_egui::egui::{self, Pos2};

    /// 在 1440×900 的界面上依次点击，返回结束时的时钟。
    fn click(points: &[(f32, f32)]) -> Clock {
        let record = sample();
        let mut clock = Clock { t: 100.0, playing: false, speed: 0, last: 240, live: false };
        let ctx = egui::Context::default();
        install(&ctx);
        let mut frame = |events: Vec<egui::Event>| {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                ui.interact(screen, ui.id().with("scene"), Sense::click_and_drag());
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                show(&mut ui, &record, &mut clock, INK, 1.0, 0.0);
            });
        };
        frame(vec![]);
        for &(x, y) in points {
            let pos = pos2(x, y);
            frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                let button = egui::PointerButton::Primary;
                let modifiers = Default::default();
                frame(vec![egui::Event::PointerButton { pos, button, pressed, modifiers }]);
            }
        }
        clock
    }

    #[test]
    fn each_control_does_only_its_own_job() {
        let c = click(&[(1368.0, 843.0)]);
        assert_eq!((c.t, c.speed, c.playing), (100.0, 1, false));
        let c = click(&[(1368.0, 843.0), (1368.0, 843.0)]);
        assert_eq!((c.t, c.speed, c.playing), (100.0, 2, false));
        let c = click(&[(62.0, 843.0)]);
        assert_eq!((c.t, c.speed, c.playing), (100.0, 0, true));
        let c = click(&[(709.5, 843.0)]);
        assert!((c.t - 120.0).abs() < 1.0 && c.speed == 0 && !c.playing, "{}", c.t);
    }
}
