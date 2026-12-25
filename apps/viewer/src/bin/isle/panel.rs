//! 选中居民时右侧的面板：需求、背包和最近做过的事。

use crate::clue;
use crate::record::{GOODS, Record, history};
use crate::ui::{CORAL, INK, PAPER, text};
use bevy_egui::egui::{self, Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

pub const PANEL_WIDTH: f32 = 372.0;
const SOFT: Color32 = Color32::from_rgb(207, 224, 220);

/// 居民面板；点了关闭则返回 true。
pub fn show(ctx: &egui::Context, record: &Record, id: usize, shown: usize) -> bool {
    let frame = &record.frames[shown];
    let mut close = false;
    let left = ctx.viewport_rect().right() - PANEL_WIDTH - 24.0;
    egui::Area::new("resident".into()).fixed_pos(pos2(left, 22.0)).show(ctx, |ui| {
        egui::Frame::new().fill(PAPER).corner_radius(16.0).inner_margin(24.0).show(ui, |ui| {
            ui.set_width(PANEL_WIDTH - 48.0);
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{id} 号居民")).size(26.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (r, press) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
                    if press.hovered() {
                        ui.painter().circle_filled(r.center(), 22.0, SOFT);
                    }
                    for s in [-1.0, 1.0] {
                        let d = vec2(6.0, 6.0 * s);
                        let line = [r.center() - d, r.center() + d];
                        ui.painter().line_segment(line, Stroke::new(2.0, INK));
                    }
                    close = press.on_hover_text("关闭").clicked();
                });
            });
            title(ui, "找吃的");
            for line in clue::lines(record, id, shown) {
                ui.label(egui::RichText::new(line).size(14.0));
            }
            title(ui, "需求满足了多少（满分 100）");
            for (name, value) in GOODS.iter().zip(frame.needs[id]) {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                text(ui, r.left_center(), Align2::LEFT_CENTER, name, 15.0, INK);
                text(ui, r.right_center(), Align2::RIGHT_CENTER, &value.to_string(), 15.0, INK);
                let track = Rect::from_min_max(
                    pos2(r.left() + 76.0, r.center().y - 4.0),
                    pos2(r.right() - 40.0, r.center().y + 4.0),
                );
                ui.painter().rect_filled(track, 4.0, SOFT);
                let mut fill = track;
                fill.set_width(track.width() * value as f32 / 100.0);
                ui.painter().rect_filled(fill, 4.0, CORAL);
            }
            let stock = frame.stock[id];
            title(ui, &format!("背包 {} / 12", stock.iter().sum::<u32>()));
            bag(ui, stock);
            // 窗口矮时少列几条，不压住时间轴
            let room = (ctx.viewport_rect().height() - 655.0) / 28.0;
            let limit = room.clamp(0.0, 7.0) as usize;
            if limit == 0 {
                return;
            }
            title(ui, "最近做过的事");
            let all = history(record, id, shown, limit);
            if all.is_empty() {
                ui.label("这段记录里还没有做过什么。");
            }
            for e in all {
                ui.horizontal_top(|ui| {
                    // 与左上角用同一套时段数
                    let start = record.famine.as_ref().map_or(0, |f| f.from);
                    let when = if e.to < start {
                        "开局前".into()
                    } else if e.from == e.to {
                        (e.to - start).to_string()
                    } else {
                        format!("{}–{}", e.from.max(start) - start, e.to - start)
                    };
                    let (r, _) = ui.allocate_exact_size(vec2(64.0, 20.0), Sense::hover());
                    let dim = Color32::from_rgb(59, 96, 102);
                    text(ui, r.left_center(), Align2::LEFT_CENTER, &when, 14.0, dim);
                    ui.add(egui::Label::new(egui::RichText::new(e.text).size(14.0)).wrap());
                });
            }
        });
    });
    close
}

fn title(ui: &mut Ui, s: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(s).size(15.0));
}

fn bag(ui: &mut Ui, stock: [u32; 5]) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.0), Sense::hover());
    let step = (r.width() - 54.0) / 4.0;
    for (good, n) in stock.into_iter().enumerate() {
        let tile = Rect::from_min_size(r.min + vec2(good as f32 * step, 0.0), vec2(54.0, 54.0));
        let alpha = if n > 0 { 1.0 } else { 0.35 };
        let [r, g, b] = if n > 0 { [220, 238, 234] } else { [237, 245, 242] };
        ui.painter().rect_filled(tile, 8.0, Color32::from_rgb(r, g, b));
        icon(ui, tile.center(), good, alpha);
        let at = pos2(tile.center().x, tile.bottom() + 14.0);
        text(ui, at, Align2::CENTER_CENTER, &n.to_string(), 14.0, INK);
        ui.interact(tile, ui.id().with(("bag", good)), Sense::hover()).on_hover_text(GOODS[good]);
    }
}

/// 与场景里同色同形的物品图标。
fn icon(ui: &Ui, c: Pos2, good: usize, alpha: f32) {
    let p = ui.painter();
    let ink = |r, g, b| Color32::from_rgb(r, g, b).gamma_multiply(alpha);
    let shape = |points: &[(f32, f32)], color| {
        let points = points.iter().map(|&(x, y)| c + vec2(x, y)).collect();
        p.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    match good {
        0 => {
            let gold = ink(217, 160, 30);
            for (x, y) in [(-11.0, -9.0), (0.0, -14.0), (11.0, -9.0)] {
                p.line_segment([c + vec2(0.0, 15.0), c + vec2(x, y)], Stroke::new(2.5, gold));
                let (a, b) = (3.8, 7.0);
                shape(&[(x - a, y), (x, y - b), (x + a, y), (x, y + b)], ink(255, 197, 58));
            }
            p.rect_filled(
                Rect::from_center_size(c + vec2(0.0, 7.0), vec2(9.0, 4.0)),
                1.0,
                ink(196, 86, 47),
            );
        }
        1 => {
            for (x, y) in [(-8.0, 7.0), (8.0, 7.0), (0.0, -6.0)] {
                p.circle_filled(c + vec2(x, y), 8.0, ink(150, 96, 60));
                p.circle_filled(c + vec2(x, y), 5.2, ink(227, 189, 134));
            }
        }
        2 => {
            shape(&[(-16.0, -1.0), (16.0, -1.0), (16.0, 14.0), (-16.0, 14.0)], ink(150, 154, 163));
            shape(&[(-9.0, -13.0), (9.0, -13.0), (9.0, -1.0), (-9.0, -1.0)], ink(178, 183, 193));
        }
        3 => {
            for (x, y) in [(-9.0, 8.0), (9.0, 8.0), (0.0, -5.0)] {
                let s = [
                    (x - 5.0, y - 5.5),
                    (x + 5.0, y - 5.5),
                    (x + 8.5, y + 5.5),
                    (x - 8.5, y + 5.5),
                ];
                shape(&s, ink(86, 102, 140));
            }
        }
        _ => {
            p.line_segment(
                [c + vec2(-6.0, 17.0), c + vec2(2.0, -8.0)],
                Stroke::new(4.0, ink(200, 160, 104)),
            );
            shape(&[(-9.0, -17.0), (14.0, -10.0), (11.0, -1.0), (-12.0, -8.0)], ink(226, 82, 61));
        }
    }
}
