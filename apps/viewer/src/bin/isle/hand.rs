//! 玩家的手：选一种动作，指着岛上的一处，点一下。

use crate::land;
use crate::live::Live;
use crate::record::{Deed, Record};
use crate::ui::{CORAL, INK, PAPER, text};
use crate::view::Clock;
use bevy::prelude::{App, Camera, GlobalTransform, Plugin, Resource, Vec2, Vec3};
use bevy_egui::egui::{self, Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

/// 正准备做的动作，和上一次没做成的原因。
#[derive(Resource, Default)]
pub struct Hand {
    pub ready: Option<Deed>,
    note: Option<&'static str>,
}

pub struct HandPlugin;

impl Plugin for HandPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Hand>();
    }
}

const DEEDS: [(Deed, &str, &str); 2] =
    [(Deed::Wither, "让麦田枯掉", "点一片麦田"), (Deed::Sow, "种一片麦田", "点一处空地")];

/// 鼠标指着哪一格；指着海时没有。
pub fn cell(camera: &Camera, eye: &GlobalTransform, at: Pos2) -> Option<[u8; 2]> {
    let ray = camera.viewport_to_world(eye, Vec2::new(at.x, at.y)).ok()?;
    ground(ray.origin, *ray.direction)
}

fn ground(from: Vec3, along: Vec3) -> Option<[u8; 2]> {
    let mut hit = Vec3::Y * 0.9;
    // 地势平缓，几次就收敛
    for _ in 0..8 {
        hit = from + along * ((hit.y - from.y) / along.y);
        hit.y = land::height(hit.x, hit.z);
    }
    let on = |v: f32| (-0.5..15.5).contains(&v).then(|| v.round().clamp(0.0, 15.0) as u8);
    Some([on(hit.x)?, on(hit.z)?])
}

/// 左侧的两个按钮。
pub fn buttons(ui: &mut Ui, hand: &mut Hand, clock: &mut Clock) {
    for (i, (deed, name, hint)) in DEEDS.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(36.0, 138.0 + i as f32 * 54.0), vec2(158.0, 46.0));
        let press = ui.interact(r, ui.id().with(name), Sense::click());
        let on = hand.ready == Some(deed);
        let (fill, ink) = if on { (INK, PAPER) } else { (PAPER, INK) };
        ui.painter().rect_filled(r, 12.0, fill);
        if press.hovered() && !on {
            ui.painter().rect_stroke(r, 12.0, Stroke::new(2.0, INK), egui::StrokeKind::Inside);
        }
        stalk(ui, pos2(r.left() + 24.0, r.center().y), deed);
        text(ui, pos2(r.left() + 46.0, r.center().y), Align2::LEFT_CENTER, name, 16.0, ink);
        if press.clicked() {
            hand.note = None;
            hand.ready = (!on).then_some(deed);
            // 只能改变现在，不能改变过去
            if hand.ready.is_some() && clock.behind() {
                clock.now();
            }
        }
        if on {
            let at = r.right_center() + vec2(12.0, 0.0);
            let words = hand.note.map_or(format!("{hint}，按 Esc 取消"), |n| n.into());
            let size =
                ui.painter().layout_no_wrap(words.clone(), egui::FontId::proportional(14.0), INK);
            let back = Rect::from_min_size(at - vec2(0.0, 16.0), size.size() + vec2(20.0, 14.0));
            ui.painter().rect_filled(back, 8.0, PAPER);
            text(ui, back.center(), Align2::CENTER_CENTER, &words, 14.0, INK);
        }
    }
}

/// 一束麦子：站着的金黄，枯的灰褐并倒向一边。
pub fn stalk(ui: &Ui, c: Pos2, deed: Deed) {
    let (color, lean) = match deed {
        Deed::Wither => (Color32::from_rgb(138, 122, 102), 7.0),
        Deed::Sow => (Color32::from_rgb(236, 172, 32), 0.0),
    };
    for x in [-6.0, 0.0, 6.0] {
        let (foot, top) = (c + vec2(x * 0.4, 11.0), c + vec2(x + lean, -5.0 + lean * 0.5));
        ui.painter().line_segment([foot, top], Stroke::new(2.0, color));
        let ear = [(-2.8, 0.0), (0.0, -6.0), (2.8, 0.0), (0.0, 5.0)];
        let ear = ear.iter().map(|&(a, b)| top + vec2(a, b)).collect();
        ui.painter().add(Shape::convex_polygon(ear, color, Stroke::NONE));
    }
}

/// 准备动手时：高亮会受影响的格子，点下去就生效。
#[allow(clippy::too_many_arguments)]
pub fn point(
    ui: &Ui,
    hand: &mut Hand,
    live: &mut Live,
    record: &mut Record,
    clock: &mut Clock,
    under: Option<[u8; 2]>,
    clicked: bool,
    project: &impl Fn(Vec3) -> Option<Pos2>,
) {
    let Some(deed) = hand.ready else { return };
    let Some(center) = under else { return };
    let color = match deed {
        Deed::Wither => CORAL,
        Deed::Sow => Color32::from_rgb(255, 214, 92),
    };
    for [x, y] in live.aim(deed, center) {
        let (x, y) = (f32::from(x), f32::from(y));
        let corners = [(-0.47, -0.47), (0.47, -0.47), (0.47, 0.47), (-0.47, 0.47)];
        let points: Option<Vec<_>> =
            corners.iter().map(|(a, b)| project(land::on(x + a, y + b) + Vec3::Y * 0.04)).collect();
        if let Some(points) = points {
            let fill = color.gamma_multiply(0.5);
            ui.painter().add(Shape::convex_polygon(points, fill, Stroke::new(2.0, color)));
        }
    }
    if !clicked {
        return;
    }
    hand.note = match live.act(deed, center, record) {
        Ok(true) => {
            hand.ready = None;
            if !clock.playing {
                clock.now();
            }
            None
        }
        Ok(false) => Some("这附近没有麦田，换一处"),
        Err(_) => Some("没能改动，请再试一次"),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointing_finds_the_cell_under_the_cursor() {
        // 与镜头相同的俯角
        let along = Vec3::new(-0.593, -0.545, -0.593).normalize();
        for cell in [[0u8, 0], [15, 15], [4, 11], [9, 2]] {
            let [x, y] = cell.map(f32::from);
            assert_eq!(ground(land::on(x, y) - along * 40.0, along), Some(cell));
        }
        assert_eq!(ground(Vec3::new(-6.0, 0.0, -6.0) - along * 40.0, along), None);
    }
}
