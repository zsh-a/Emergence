//! 界面：左上角的时段、底部时间轴、场景里的小标签和居民面板。

use crate::land;
use crate::panel::{self, PANEL_WIDTH};
use crate::people::Staging;
use crate::record::{Event, GOODS, Record};
use crate::view::{Clock, Daylight, Rig, SPEEDS, Selected, WALK};
use bevy::prelude::{
    App, Camera, Camera3d, GlobalTransform, IntoScheduleConfigs, Local, Plugin, Res, ResMut,
    Resource, Result, Single, Vec3, With, resource_exists,
};
use bevy_egui::egui::{
    self, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect, Sense, Shape,
    Stroke, Ui, pos2, vec2,
};
use bevy_egui::{EguiContexts, EguiPrimaryContextPass};
use std::sync::Arc;

/// 思源黑体，SIL OFL 1.1，许可见 assets/fonts/LICENSE.txt。
const FONT: &[u8] = include_bytes!("../../../assets/fonts/SourceHanSansCN-Regular.otf");

pub const INK: Color32 = Color32::from_rgb(18, 52, 58);
pub const PAPER: Color32 = Color32::from_rgb(246, 251, 248);
const MOON: Color32 = Color32::from_rgb(230, 236, 250);
const GOLD: Color32 = Color32::from_rgb(255, 197, 58);
pub const CORAL: Color32 = Color32::from_rgb(233, 113, 90);

/// 时间轴的预计算：每格的成交次数，和合作做成工具的时段。
#[derive(Resource)]
struct Axis {
    bars: Vec<u32>,
    made: Vec<usize>,
}

const BARS: usize = 60;

impl Axis {
    fn new(record: &Record) -> Self {
        let mut bars = vec![0; BARS];
        let mut made = Vec::new();
        for (t, f) in record.frames.iter().enumerate().skip(1) {
            for e in &f.events {
                match e {
                    Event::Traded { .. } => bars[(t - 1) * BARS / record.last()] += 1,
                    Event::Completed { .. } => made.push(t),
                    _ => {}
                }
            }
        }
        Self { bars, made }
    }
}

pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        let axis = Axis::new(app.world().resource::<Record>());
        app.insert_resource(axis)
            .add_systems(EguiPrimaryContextPass, draw.run_if(resource_exists::<Axis>));
    }
}

fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("han".into(), Arc::new(FontData::from_static(FONT)));
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "han".into());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Light);
    // 重复布局会让同一次点击生效两次
    ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    ctx.all_styles_mut(|style| {
        style.visuals.override_text_color = Some(INK);
        style.interaction.selectable_labels = false;
    });
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut contexts: EguiContexts,
    record: Res<Record>,
    axis: Res<Axis>,
    staging: Res<Staging>,
    light: Res<Daylight>,
    mut clock: ResMut<Clock>,
    mut selected: ResMut<Selected>,
    mut rig: ResMut<Rig>,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    mut styled: Local<bool>,
    mut wheel: Local<f64>,
) -> Result {
    let ctx = contexts.ctx_mut()?.clone();
    if !*styled {
        install(&ctx);
        *styled = true;
        // 新字体从下一帧起可用
        return Ok(());
    }
    let full = ctx.viewport_rect();
    let mut root = Ui::new(
        ctx.clone(),
        "isle".into(),
        egui::UiBuilder::new().layer_id(egui::LayerId::background()).max_rect(full),
    );
    let ui = &mut root;
    let (camera, eye) = *camera;
    let project = |at: Vec3| camera.world_to_viewport(eye, at).ok().map(|p| pos2(p.x, p.y));

    // 场景在最底层，后加的控件优先接收点击
    let scene = ui.interact(full, ui.id().with("scene"), Sense::click_and_drag());
    let nearest = |p: Pos2| {
        let body = |id| project(staging.head(id, clock.phase()) - Vec3::Y * 0.4);
        (0..record.frames[0].people.len())
            .filter_map(|id| Some((id, body(id)?.distance(p))))
            .filter(|(_, d)| *d < 26.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    };
    let before = selected.0;
    let under = scene.hover_pos().and_then(nearest);
    if under.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if scene.clicked() {
        selected.0 = scene.interact_pointer_pos().and_then(nearest);
    }
    if scene.dragged() && scene.drag_delta() != egui::Vec2::ZERO {
        // 拖动画面即不再跟随
        selected.0 = None;
        let d = scene.drag_delta() / full.height();
        rig.pan(bevy::prelude::Vec2::new(d.x, d.y));
    }
    let (now, scroll) = ctx.input(|i| (i.time, i.smooth_scroll_delta().y));
    if scene.contains_pointer() && scroll.abs() > 2.0 && now - *wheel > 0.3 {
        *wheel = now;
        rig.zoom(scroll.signum() as i32);
    }
    ctx.input(|i| {
        use egui::Key;
        if i.key_pressed(Key::Space) {
            clock.toggle();
        }
        for (key, step) in [(Key::ArrowLeft, -1.0), (Key::ArrowRight, 1.0)] {
            if i.key_pressed(key) {
                let t = clock.t.round() + step;
                clock.set(t);
            }
        }
        if i.key_pressed(Key::Escape) {
            if selected.0.is_none() {
                rig.home();
            }
            selected.0 = None;
        }
    });

    let front = blend(MOON, INK, light.0);
    tags(ui, &record, &clock, &project);
    for (id, fill, ink) in
        [(selected.0, INK, PAPER), (under.filter(|id| selected.0 != Some(*id)), PAPER, INK)]
    {
        if let Some(id) = id
            && let Some(p) = project(staging.head(id, clock.phase()))
        {
            label(ui, p - vec2(0.0, 24.0), &format!("{id} 号"), fill, ink);
        }
    }
    heading(ui, &record, &clock, front, rig.closeness());
    timeline(ui, &axis, &mut clock, record.last(), front, light.0, rig.closeness());
    rig.covered = 0.0;
    if let Some(id) = selected.0 {
        rig.covered = (PANEL_WIDTH + 32.0) / full.height();
        if panel::show(&ctx, &record, id, clock.shown()) {
            selected.0 = None;
        }
    }
    // 看完一个人，全岛视角回到正中；拖动画面时听用户的
    if before.is_some() && selected.0.is_none() && rig.level == 0 && !scene.dragged() {
        rig.home();
    }
    Ok(())
}

pub fn text(ui: &Ui, at: Pos2, align: Align2, s: &str, size: f32, color: Color32) -> Rect {
    ui.painter().text(at, align, s, FontId::proportional(size), color)
}

/// 居中的小标签，返回占用的区域。
fn label(ui: &Ui, center: Pos2, s: &str, fill: Color32, ink: Color32) -> Rect {
    let galley = ui.painter().layout_no_wrap(s.into(), FontId::proportional(14.0), ink);
    let rect = Rect::from_center_size(center, galley.size() + vec2(22.0, 10.0));
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    rect
}

/// 成交与合作做成工具时，在原地标出来，过一会儿收起。
fn tags(ui: &Ui, record: &Record, clock: &Clock, project: &impl Fn(Vec3) -> Option<Pos2>) {
    // 快放时多停几个时段，保证读得完
    let stay = 1.5 * SPEEDS[clock.speed].powf(0.8);
    let first = (clock.t - stay).max(0.0) as usize;
    let mut taken: Vec<Rect> = Vec::new();
    for k in (first..=clock.phase().0 + 1).rev() {
        let age = clock.t - (k as f32 - 1.0 + WALK);
        if k == 0 || age < 0.0 || age > stay {
            continue;
        }
        for e in &record.frames[k].events {
            let (pos, words) = match e {
                Event::Traded { from, to, give, ask, pos } => {
                    let of = |(g, n): (usize, u32)| format!("{n} 件{}", GOODS[g]);
                    (pos, format!("{from} 号用 {}换来 {to} 号的 {}", of(*give), of(*ask)))
                }
                Event::Completed { pos, workers, output } => {
                    let mut who = workers.clone();
                    who.sort_unstable();
                    who.dedup();
                    (pos, format!("{} 人投料，做成 {output} 件工具", who.len()))
                }
                _ => continue,
            };
            let ground = land::on(f32::from(pos[0]), f32::from(pos[1]));
            let Some(foot) = project(ground + Vec3::Y * 1.5) else { continue };
            let mut at = foot - vec2(0.0, 36.0);
            // 与更新的标签重叠时让到上方
            while taken.iter().any(|r| r.expand2(vec2(120.0, 16.0)).contains(at)) {
                at.y -= 8.0;
            }
            ui.painter().line_segment([at, foot], Stroke::new(2.0, PAPER));
            taken.push(label(ui, at, &words, PAPER, INK));
        }
    }
}

fn heading(ui: &Ui, record: &Record, clock: &Clock, front: Color32, close: f32) {
    let shown = clock.shown();
    let mut spots: Vec<_> = record.trades(shown).collect();
    let deals = spots.len();
    spots.sort_unstable();
    spots.dedup();
    let second = match deals {
        0 => "还没有人成交".to_string(),
        n => format!("成交过 {n} 次，点亮了 {} 处", spots.len()),
    };
    let front = blend(front, INK, close);
    if close > 0.0 {
        let back = Rect::from_min_size(pos2(24.0, 22.0), vec2(262.0, 80.0));
        ui.painter().rect_filled(back, 14.0, PAPER.gamma_multiply(close));
    }
    text(ui, pos2(40.0, 30.0), Align2::LEFT_TOP, &format!("第 {shown} 时段"), 26.0, front);
    text(ui, pos2(40.0, 68.0), Align2::LEFT_TOP, &second, 15.0, front);
}

fn timeline(
    ui: &mut Ui,
    axis: &Axis,
    clock: &mut Clock,
    last: usize,
    front: Color32,
    day: f32,
    close: f32,
) {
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
        clock.set((p.x - track.left()) / track.width() * last as f32);
    }
    let x = |t: f32| track.left() + t / last as f32 * track.width();
    let most = axis.bars.iter().copied().max().unwrap_or(1).max(1) as f32;
    let width = track.width() / BARS as f32;
    for (i, &n) in axis.bars.iter().enumerate() {
        let left = track.left() + i as f32 * width;
        let tall = 3.0 + n as f32 / most * 31.0;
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
    let head = Rect::from_center_size(pos2(x(clock.t), track.center().y), vec2(3.0, 48.0));
    ui.painter().rect_filled(head, 1.5, front);

    let y = bar.top() + 16.0;
    let mut at = track.left();
    for (i, tall) in [5.0, 11.0, 8.0].into_iter().enumerate() {
        let left = at + i as f32 * 5.0;
        let r = Rect::from_min_max(pos2(left, y + 5.0 - tall), pos2(left + 3.0, y + 5.0));
        ui.painter().rect_filled(r, 0.0, front);
    }
    at = text(ui, pos2(at + 20.0, y), Align2::LEFT_CENTER, "成交次数", 13.0, front).right();
    ui.painter().circle_filled(pos2(at + 24.0, y), 4.0, CORAL);
    text(ui, pos2(at + 34.0, y), Align2::LEFT_CENTER, "合作做成工具", 13.0, front);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::tests::sample;

    /// 在 1440×900 的界面上依次点击，返回结束时的时钟。
    fn click(points: &[(f32, f32)]) -> Clock {
        let axis = Axis::new(&sample());
        let mut clock = Clock { t: 100.0, playing: false, speed: 0, last: 240 };
        let ctx = egui::Context::default();
        install(&ctx);
        let mut frame = |events: Vec<egui::Event>| {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                ui.interact(screen, ui.id().with("scene"), Sense::click_and_drag());
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                timeline(&mut ui, &axis, &mut clock, 240, INK, 1.0, 0.0);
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
