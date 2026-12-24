//! 底部时间线。慢速时逐轮逐人，快进时改为按窗口聚合；研究日志始终完整。

use super::plot::{Line, curves};
use super::{Action, Selection, dim};
use crate::bridge::Slot;
use crate::theme;
use bevy_egui::egui::{self, Align2, FontId, Pos2, Rect, Stroke, StrokeKind};
use emergence_runtime::chain;
use emergence_runtime::core::{Action as Act, AgentId};
use emergence_runtime::sim::RoundRecord;

pub fn show(ui: &mut egui::Ui, slot: &Slot, selection: &Selection, out: &mut Vec<Action>) {
    let view = &slot.view;
    if !slot.animated() {
        ui.label("快进中：时间线按窗口聚合，每笔事件仍写入日志");
        let n = view.run.agents.len() as f64;
        let get = |p: &emergence_runtime::view::CurvePoint| {
            // 每人每轮参与的成交数
            2.0 * p.exchanges as f64 / (n * emergence_runtime::view::CURVE_WINDOW as f64)
        };
        let points = view.curve.iter().map(|p| (p.end_round, get(p))).collect();
        let line = Line { name: "每人每轮成交参与率", color: theme::GOOD, points };
        curves(ui, 180.0, &[line], None);
        return;
    }
    if view.recent.is_empty() {
        ui.label("时间线");
        dim(ui, "还没有事件。");
        return;
    }
    ui.horizontal(|ui| {
        ui.label("时间线");
        let painter = ui.painter().clone();
        let key = |ui: &mut egui::Ui, mark: Mark, text: &str| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 14.0), egui::Sense::hover());
            paint(&painter, rect, mark);
            dim(ui, text);
        };
        key(ui, Mark::Consumed(1), "成交并消费");
        key(ui, Mark::Traded(1), "成交（色块为换到的物品）");
        key(ui, Mark::Refused, "本人同意、对方拒绝");
        key(ui, Mark::Kept, "本人保留");
        key(ui, Mark::Same, "同类");
        dim(ui, "点击任意一格查看该次决策");
    });
    grid(ui, slot, selection, out);
}

#[derive(Clone, Copy)]
enum Mark {
    Consumed(u8),
    Traded(u8),
    Refused,
    Kept,
    Same,
}

fn mark(r: &RoundRecord, index: usize, agent: AgentId) -> Mark {
    let choice = &r.choices[index];
    if let Some(item) = chain::consumed(r, agent) {
        return Mark::Consumed(item.kind.0);
    }
    if let Some(link) = chain::acquisition(r, agent) {
        return Mark::Traded(link.got.kind.0);
    }
    match choice.action {
        _ if choice.obs.own == choice.obs.shown => Mark::Same,
        Act::Accept => Mark::Refused,
        Act::Keep => Mark::Kept,
    }
}

fn paint(painter: &egui::Painter, rect: Rect, mark: Mark) {
    let c = rect.center();
    let block = Rect::from_center_size(c, egui::vec2(12.0, 9.0));
    match mark {
        Mark::Consumed(k) => {
            painter.rect_filled(block, 2.0, theme::KIND[k as usize]);
            painter.rect_stroke(
                block.expand(2.0),
                3.0,
                Stroke::new(1.5, theme::TEXT),
                StrokeKind::Outside,
            );
        }
        Mark::Traded(k) => {
            painter.rect_filled(block, 2.0, theme::KIND[k as usize]);
        }
        Mark::Refused => {
            let d = egui::vec2(3.5, 3.5);
            let e = egui::vec2(3.5, -3.5);
            painter.line_segment([c - d, c + d], Stroke::new(1.5, theme::BAD));
            painter.line_segment([c - e, c + e], Stroke::new(1.5, theme::BAD));
        }
        Mark::Kept => {
            let half = egui::vec2(4.0, 0.0);
            painter.line_segment([c - half, c + half], Stroke::new(1.5, theme::DIM));
        }
        Mark::Same => {
            painter.circle_filled(c, 1.5, theme::DIM);
        }
    }
}

fn grid(ui: &mut egui::Ui, slot: &Slot, selection: &Selection, out: &mut Vec<Action>) {
    let view = &slot.view;
    let agents = &view.run.agents;
    let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click());
    let area = response.rect;
    let font = FontId::proportional(11.0);
    let (left, header) = (44.0, 14.0);
    let row = ((area.height() - header) / agents.len() as f32).min(20.0);
    // 列宽固定按完整时间线计算，避免开头几轮被拉得很宽
    let column = ((area.width() - left) / 24.0).min(60.0);
    let cell = |c: usize, r: usize| {
        let min =
            Pos2::new(area.left() + left + c as f32 * column, area.top() + header + r as f32 * row);
        Rect::from_min_size(min, egui::vec2(column, row))
    };
    for (r, spec) in agents.iter().enumerate() {
        let line = cell(0, r);
        if spec.id == selection.agent {
            let full = Rect::from_min_max(
                Pos2::new(area.left(), line.top()),
                Pos2::new(area.right(), line.bottom()),
            );
            painter.rect_filled(full, 0.0, theme::ACCENT.gamma_multiply(0.14));
        }
        painter.text(
            Pos2::new(area.left() + 4.0, line.center().y),
            Align2::LEFT_CENTER,
            spec.id,
            font.clone(),
            if spec.id == selection.agent { theme::TEXT } else { theme::DIM },
        );
    }
    let linked = |round: u64, agent: AgentId| {
        selection
            .pinned
            .as_ref()
            .is_some_and(|c| c.agent == agent && c.links.iter().any(|l| l.round == round))
    };
    for (c, record) in view.recent.iter().enumerate() {
        let top = cell(c, 0);
        let shown = record.round == view.displayed_round;
        if shown {
            let full = Rect::from_min_max(top.min, Pos2::new(top.right(), area.bottom()));
            painter.rect_filled(full, 0.0, theme::FAINT.gamma_multiply(0.5));
        }
        painter.text(
            Pos2::new(top.center().x, area.top()),
            Align2::CENTER_TOP,
            record.round,
            font.clone(),
            if shown { theme::TEXT } else { theme::DIM },
        );
        for (r, spec) in agents.iter().enumerate() {
            let rect = cell(c, r);
            paint(&painter, rect, mark(record, r, spec.id));
            if linked(record.round, spec.id) {
                painter.rect_stroke(
                    rect.shrink(1.0),
                    2.0,
                    Stroke::new(1.5, theme::ACCENT),
                    StrokeKind::Inside,
                );
            }
        }
    }
    let Some(p) = response.interact_pointer_pos().filter(|_| response.clicked()) else { return };
    let (x, y) = (p.x - area.left() - left, p.y - area.top() - header);
    if x < 0.0 || y < 0.0 {
        return;
    }
    let (c, r) = ((x / column) as usize, (y / row) as usize);
    if let (Some(record), Some(spec)) = (view.recent.get(c), agents.get(r)) {
        out.push(Action::Goto { round: record.round, agent: spec.id });
        // 点击消费时直接展开取得链
        if chain::consumed(record, spec.id).is_some() {
            let find = |round: u64| {
                let found = view.recent.iter().find(|r| r.round == round).cloned();
                Ok(found)
            };
            if let Ok(Some(found)) = chain::trace_consumption(spec.id, record.round, find)
                && found.complete
            {
                out.push(Action::Pin(Some(found)));
            }
        }
    }
}
