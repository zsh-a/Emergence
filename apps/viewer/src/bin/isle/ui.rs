//! 界面：左上角的时段、底部时间轴、场景里的小标签和居民面板。

use crate::clue;
use crate::hand::{self, Hand};
use crate::land;
use crate::live::Live;
use crate::panel::{self, PANEL_WIDTH};
use crate::people::Staging;
use crate::record::{Deed, Event, GOODS, HUNGRY, Record};
use crate::timeline;
use crate::trial;
use crate::view::{Clock, Daylight, Rig, SPEEDS, Selected, WALK};
use bevy::prelude::{
    App, Camera, Camera3d, GlobalTransform, Local, Plugin, Res, ResMut, Result, Single, Vec3, With,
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
pub const GOLD: Color32 = Color32::from_rgb(255, 197, 58);
pub const CORAL: Color32 = Color32::from_rgb(233, 113, 90);

pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(EguiPrimaryContextPass, draw);
    }
}

pub fn install(ctx: &egui::Context) {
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

pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut contexts: EguiContexts,
    mut record: ResMut<Record>,
    mut live: Option<ResMut<Live>>,
    mut hand: ResMut<Hand>,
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
    let aiming = hand.ready.is_some();
    let under = scene.hover_pos().filter(|_| !aiming).and_then(nearest);
    if under.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if scene.clicked() && !aiming {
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
            if aiming {
                hand.ready = None;
            } else {
                if selected.0.is_none() {
                    rig.home();
                }
                selected.0 = None;
            }
        }
    });

    // 渐变到一半时会与海面同色，所以到点直接换
    let day = if light.0 > 0.6 { 1.0 } else { 0.0 };
    let front = blend(MOON, INK, day);
    if let Some(live) = &mut live {
        let cell = scene.hover_pos().and_then(|p| hand::cell(camera, eye, p));
        let press = scene.clicked();
        hand::point(ui, &mut hand, live, &mut record, &mut clock, cell, press, &project);
    }
    let frame = &record.frames[clock.shown()];
    for (id, _) in frame.needs.iter().enumerate().filter(|(_, n)| n[0] < HUNGRY) {
        if let Some(p) = project(staging.head(id, clock.phase())) {
            bowl(ui, p - vec2(0.0, 5.0));
        }
    }
    tags(ui, &record, &clock, &project);
    if let Some(id) = selected.0 {
        clue::marks(ui, &record, id, clock.shown(), &project);
        hand.asked = true;
    }
    for (id, fill, ink) in
        [(selected.0, INK, PAPER), (under.filter(|id| selected.0 != Some(*id)), PAPER, INK)]
    {
        if let Some(id) = id
            && let Some(p) = project(staging.head(id, clock.phase()))
        {
            label(ui, p - vec2(0.0, 28.0), &format!("{id} 号"), fill, ink);
        }
    }
    if record.famine.is_some() {
        trial::heading(ui, &record, &clock, front, rig.closeness());
    } else {
        heading(ui, &record, &clock, front, rig.closeness());
    }
    timeline::show(ui, &record, &mut clock, front, day, rig.closeness());
    if let Some(live) = &mut live {
        let top = if record.famine.is_some() { 164.0 } else { 138.0 };
        if live.over() {
            hand.ready = None;
        } else {
            hand::buttons(ui, &mut hand, &mut clock, top, live.packs());
        }
        trial::controls(ui, live, &record, &clock, top);
        if !hand.asked && !live.over() {
            let rows = if record.famine.is_some() { 2.0 } else { 3.0 };
            let at = pos2(36.0 + hand::WIDTH / 2.0, top + rows * 54.0 + 14.0);
            label(ui, at, "点居民，看他们去哪找吃的", PAPER, INK);
            label(ui, at + vec2(0.0, 32.0), "走得太快就按空格暂停", PAPER, INK);
        }
    }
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
    let mut put = |pos: &[u8; 2], words: &str| {
        let ground = land::on(f32::from(pos[0]), f32::from(pos[1]));
        let Some(foot) = project(ground + Vec3::Y * 1.5) else { return };
        let mut at = foot - vec2(0.0, 36.0);
        // 与更新的标签重叠时让到上方
        while taken.iter().any(|r| r.expand2(vec2(120.0, 16.0)).contains(at)) {
            at.y -= 8.0;
        }
        ui.painter().line_segment([at, foot], Stroke::new(2.0, PAPER));
        taken.push(label(ui, at, words, PAPER, INK));
    };
    for act in &record.acts {
        // 点下去就有回应，不等这个时段演完
        let age = clock.t - (act.at as f32 - 1.0);
        if (0.0..=stay + 1.0).contains(&age) {
            let words = match act.deed {
                Deed::Wither => "这片麦田枯了",
                Deed::Sow => "种下一片麦田",
            };
            put(&act.center, words);
        }
    }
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
            put(pos, &words);
        }
    }
}

/// 空碗：正在挨饿。
pub fn bowl(ui: &Ui, c: Pos2) {
    ui.painter().circle_filled(c, 9.0, PAPER);
    let rim = (0..=8).map(|i| {
        let a = i as f32 / 8.0 * std::f32::consts::PI;
        c + vec2(a.cos() * 6.0, a.sin() * 5.5 - 2.0)
    });
    ui.painter().add(Shape::convex_polygon(rim.collect(), CORAL, Stroke::NONE));
}

/// 上次动手前后，平均有几人挨饿；日子还短时先不下结论。
fn verdict(record: &Record, shown: usize) -> Option<String> {
    const SPAN: usize = 60;
    let act = record.acts.iter().rev().find(|a| a.at <= shown)?;
    let name = match act.deed {
        Deed::Wither => "枯掉",
        Deed::Sow => "种下",
    };
    let since = shown - act.at;
    if since < 20 {
        return Some(format!("麦田刚{name}，再看一会儿"));
    }
    let before = record.hunger((act.at + 1).saturating_sub(SPAN)..act.at + 1);
    let after = record.hunger(shown + 1 - since.min(SPAN)..shown + 1);
    Some(format!("{name}前平均 {before:.1} 人挨饿，最近平均 {after:.1} 人"))
}

fn heading(ui: &Ui, record: &Record, clock: &Clock, front: Color32, close: f32) {
    let shown = clock.shown();
    let front = blend(front, INK, close);
    if close > 0.0 {
        let back = Rect::from_min_size(pos2(24.0, 22.0), vec2(326.0, 104.0));
        ui.painter().rect_filled(back, 14.0, PAPER.gamma_multiply(close));
    }
    text(ui, pos2(40.0, 30.0), Align2::LEFT_TOP, &format!("第 {shown} 时段"), 26.0, front);
    bowl(ui, pos2(49.0, 78.0));
    let hungry = record.frames[shown].hungry();
    let deals = record.trades(0..shown + 1).count();
    let words = format!("{hungry} 人在挨饿，成交过 {deals} 次");
    text(ui, pos2(66.0, 78.0), Align2::LEFT_CENTER, &words, 15.0, front);
    if let Some(words) = verdict(record, shown) {
        text(ui, pos2(40.0, 94.0), Align2::LEFT_TOP, &words, 15.0, front);
    }
}
