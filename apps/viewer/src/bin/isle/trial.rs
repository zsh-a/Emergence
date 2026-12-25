//! 荒年的界面：目标与倒计时、开局按钮、打完后的结算。

use crate::hand::WIDTH;
use crate::live::{Chapter, Live};
use crate::record::Record;
use crate::ui::{CORAL, INK, PAPER, blend, bowl, text};
use crate::view::Clock;
use bevy_egui::egui::{self, Align2, Color32, Rect, Sense, Stroke, Ui, pos2, vec2};
use emergence_runtime::study::famine::{GAP, WAVES};
use std::time::{SystemTime, UNIX_EPOCH};

const SOFT: Color32 = Color32::from_rgb(207, 224, 220);

/// 开局 `passed` 个时段后，还要枯几片、离下一片几个时段。
fn coming(passed: usize) -> (usize, usize) {
    let (gap, waves) = (GAP as usize, WAVES as usize);
    (waves.saturating_sub(passed / gap + 1), gap - passed % gap)
}

pub fn heading(ui: &Ui, record: &Record, clock: &Clock, front: Color32, close: f32) {
    let Some(f) = &record.famine else { return };
    let shown = clock.shown();
    let passed = shown.saturating_sub(f.from);
    let front = blend(front, INK, close);
    if close > 0.0 {
        let back = Rect::from_min_size(pos2(24.0, 22.0), vec2(344.0, 130.0));
        ui.painter().rect_filled(back, 14.0, PAPER.gamma_multiply(close));
    }
    let line = |y: f32, s: &str| text(ui, pos2(40.0, y), Align2::LEFT_CENTER, s, 15.0, front);
    let title = format!("荒年第 {passed} / {} 时段", f.length);
    text(ui, pos2(40.0, 30.0), Align2::LEFT_TOP, &title, 26.0, front);
    bowl(ui, pos2(49.0, 78.0));
    let hungry = record.frames[shown].hungry();
    let words = format!("{hungry} 人在挨饿，平时平均 {:.1} 人", f.usual);
    text(ui, pos2(66.0, 78.0), Align2::LEFT_CENTER, &words, 15.0, front);
    if passed == 0 {
        line(103.0, &format!("目标：整局平均不超过 {:.1} 人挨饿", f.line));
    } else {
        let average = record.hunger(f.from + 1..shown + 1);
        line(103.0, &format!("至今平均 {average:.1} 人，整局不超过 {:.1} 人就算赢", f.line));
    }
    match coming(passed) {
        _ if passed >= f.length => line(128.0, "荒年结束了"),
        (0, _) => line(128.0, "麦田不会再枯了，撑到最后"),
        (left, wait) => line(128.0, &format!("{wait} 个时段后再枯一片，还有 {left} 片")),
    };
}

/// 每次开局换一场。
fn fresh() -> Chapter {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    Chapter::Famine((now % 10_000) as u64)
}

fn button(ui: &mut Ui, r: Rect, name: &str, strong: bool) -> bool {
    let press = ui.interact(r, ui.id().with(("trial", name)), Sense::click());
    let (fill, ink) = if strong { (INK, PAPER) } else { (PAPER, INK) };
    ui.painter().rect_filled(r, 12.0, fill);
    if press.hovered() || !strong {
        let width = if press.hovered() { 2.0 } else { 1.0 };
        let edge = if strong { CORAL } else { INK };
        ui.painter().rect_stroke(r, 12.0, Stroke::new(width, edge), egui::StrokeKind::Inside);
    }
    text(ui, r.center(), Align2::CENTER_CENTER, name, 16.0, ink);
    press.clicked()
}

/// 动作按钮下方的开局或离开，以及打完后的结算。
pub fn controls(ui: &mut Ui, live: &mut Live, record: &Record, clock: &Clock, top: f32) {
    let row = |i: f32| Rect::from_min_size(pos2(36.0, top + i * 54.0), vec2(WIDTH, 46.0));
    let Some(f) = &record.famine else {
        if button(ui, row(2.0), "开始一场荒年", true) {
            live.next = Some(fresh());
        }
        return;
    };
    let below = if live.over() { 0.0 } else { 1.0 };
    if button(ui, row(below), "回到自由动手", false) {
        live.next = Some(Chapter::Free);
    }
    let end = f.from + f.length;
    // 往回拖时收起结算，方便回看
    if clock.shown() < end || live.rivals().is_empty() {
        return;
    }
    let mine = f64::from(record.hunger(f.from + 1..end + 1));
    let won = mine <= f64::from(f.line);
    let card = Rect::from_center_size(ui.max_rect().center(), vec2(520.0, 408.0));
    // 挡住穿过卡片的点击
    ui.interact(card, ui.id().with("card"), Sense::click_and_drag());
    ui.painter().rect_filled(card, 18.0, PAPER);
    let left = card.left() + 32.0;
    let title = if won { "撑过去了" } else { "没撑住" };
    text(ui, pos2(left, card.top() + 28.0), Align2::LEFT_TOP, title, 30.0, INK);
    let number = format!("第 {} 号荒年", f.number);
    let at = pos2(card.right() - 32.0, card.top() + 40.0);
    text(ui, at, Align2::RIGHT_TOP, &number, 15.0, INK);
    let words = format!("整局平均 {mine:.1} 人挨饿，目标是不超过 {:.1} 人", f.line);
    text(ui, pos2(left, card.top() + 78.0), Align2::LEFT_TOP, &words, 16.0, INK);
    let note = "同一场荒年，换几种种法会怎样（平均挨饿人数）";
    text(ui, pos2(left, card.top() + 120.0), Align2::LEFT_TOP, note, 14.0, INK);

    let mut rows = vec![("你", mine)];
    rows.extend(live.rivals());
    rows.sort_by(|a, b| a.1.total_cmp(&b.1));
    let most = rows.iter().map(|r| r.1).fold(f64::from(f.line), f64::max).max(0.1);
    let (start, full) = (left + 112.0, 300.0);
    for (i, (name, n)) in rows.into_iter().enumerate() {
        let y = card.top() + 166.0 + i as f32 * 34.0;
        text(ui, pos2(left, y), Align2::LEFT_CENTER, name, 15.0, INK);
        let bar = vec2((n / most) as f32 * full, 16.0);
        let bar = Rect::from_min_size(pos2(start, y - 8.0), bar);
        ui.painter().rect_filled(bar, 4.0, if name == "你" { CORAL } else { SOFT });
        let at = pos2(bar.right() + 8.0, y);
        text(ui, at, Align2::LEFT_CENTER, &format!("{n:.1}"), 14.0, INK);
    }
    let x = start + (f64::from(f.line) / most) as f32 * full;
    let ends = [pos2(x, card.top() + 148.0), pos2(x, card.top() + 286.0)];
    ui.painter().add(egui::Shape::dashed_line(&ends, Stroke::new(1.5, INK), 5.0, 4.0));

    let place = |i: f32| {
        let at = pos2(left + i * 156.0, card.bottom() - 74.0);
        Rect::from_min_size(at, vec2(144.0, 46.0))
    };
    if button(ui, place(0.0), "再来一场", true) {
        live.next = Some(fresh());
    }
    if button(ui, place(1.0), "同一场再试", false) {
        live.next = Some(Chapter::Famine(f.number));
    }
    if button(ui, place(2.0), "自由动手", false) {
        live.next = Some(Chapter::Free);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_countdown_matches_the_waves() {
        assert_eq!(coming(0), (4, 60));
        assert_eq!(coming(59), (4, 1));
        assert_eq!(coming(60), (3, 60));
        assert_eq!(coming(239), (1, 1));
        assert_eq!(coming(240).0, 0);
        assert_eq!(coming(360).0, 0);
    }
}
