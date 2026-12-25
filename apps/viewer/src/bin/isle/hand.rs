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

/// 左侧按钮的宽度
pub const WIDTH: f32 = 204.0;

pub struct HandPlugin;

impl Plugin for HandPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Hand>();
    }
}

const DEEDS: [(Deed, &str, &str); 2] = [
    (Deed::Sow, "种一片麦田", "点一处空地，越红离麦田越远"),
    (Deed::Wither, "让麦田枯掉", "点一片麦田"),
];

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

/// 左侧从 `top` 往下的动作按钮。荒年里只能种，`packs` 是剩下的份数。
pub fn buttons(ui: &mut Ui, hand: &mut Hand, clock: &mut Clock, top: f32, packs: Option<usize>) {
    let deeds = if packs.is_some() { &DEEDS[..1] } else { &DEEDS[..] };
    for (i, &(deed, name, hint)) in deeds.iter().enumerate() {
        let r = Rect::from_min_size(pos2(36.0, top + i as f32 * 54.0), vec2(WIDTH, 46.0));
        if packs == Some(0) {
            ui.painter().rect_filled(r, 12.0, PAPER.gamma_multiply(0.6));
            text(ui, r.center(), Align2::CENTER_CENTER, "麦种用完了", 16.0, INK);
            hand.ready = None;
            continue;
        }
        let press = ui.interact(r, ui.id().with(name), Sense::click());
        let on = hand.ready == Some(deed);
        let (fill, ink) = if on { (INK, PAPER) } else { (PAPER, INK) };
        ui.painter().rect_filled(r, 12.0, fill);
        if press.hovered() && !on {
            ui.painter().rect_stroke(r, 12.0, Stroke::new(2.0, INK), egui::StrokeKind::Inside);
        }
        let label = packs.map_or(name.into(), |n| format!("{name}，剩 {n} 份"));
        stalk(ui, pos2(r.left() + 24.0, r.center().y), deed);
        text(ui, pos2(r.left() + 46.0, r.center().y), Align2::LEFT_CENTER, &label, 16.0, ink);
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

/// 每一格离此刻最近的麦田有几步。
fn distances(record: &Record) -> impl Iterator<Item = ([u8; 2], u32)> {
    let now = record.last();
    let fields: Vec<_> =
        record.sites.iter().filter(|s| s.good == 0 && s.alive(now)).map(|s| s.pos).collect();
    (0..16u8).flat_map(|x| (0..16u8).map(move |y| [x, y])).map(move |[x, y]| {
        let far = fields.iter().map(|f| u32::from(x.abs_diff(f[0])) + u32::from(y.abs_diff(f[1])));
        ([x, y], far.min().unwrap_or(u32::MAX))
    })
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
    let tile = |[x, y]: [u8; 2], half: f32| -> Option<Vec<Pos2>> {
        let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
        let at = |(a, b)| land::on(f32::from(x) + a, f32::from(y) + b) + Vec3::Y * 0.04;
        corners.into_iter().map(|c| project(at(c))).collect()
    };
    if deed == Deed::Sow {
        for (cell, far) in distances(record) {
            let depth = far.saturating_sub(2).min(6) as f32 / 6.0;
            if let Some(points) = tile(cell, 0.5).filter(|_| depth > 0.0) {
                let fill = CORAL.gamma_multiply(depth * 0.55);
                ui.painter().add(Shape::convex_polygon(points, fill, Stroke::NONE));
            }
        }
    }
    let Some(center) = under else { return };
    let color = match deed {
        Deed::Wither => CORAL,
        Deed::Sow => Color32::from_rgb(255, 214, 92),
    };
    for cell in live.aim(deed, center) {
        if let Some(points) = tile(cell, 0.47) {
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
        Ok(false) if deed == Deed::Wither => Some("这附近没有麦田，换一处"),
        Ok(false) => Some("这里种不了，换一处"),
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
