//! 居民关系图。环形位置没有地理含义，实体只保存展示状态。

use crate::bridge::{Bridge, FrameSet};
use crate::theme;
use crate::workbench::{Selection, Stage};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use emergence_runtime::control::Speed;
use emergence_runtime::core::{AgentId, EventKind, KINDS};
use emergence_runtime::sim::RoundRecord;
use emergence_runtime::view::WorldView;
use std::sync::Arc;

const NODE: f32 = 30.0;

/// 稳定编号到实体的映射，只在当前场景有效。
#[derive(Component)]
struct Node(usize);
#[derive(Component)]
struct Token(usize);
#[derive(Component)]
struct Halo(usize);
#[derive(Component)]
struct Edge(usize);
#[derive(Component)]
struct Belongs;

#[derive(Resource)]
struct Assets2d {
    shapes: [Handle<Mesh>; KINDS],
    small: [Handle<Mesh>; KINDS],
    colors: [Handle<ColorMaterial>; KINDS],
    ring: Handle<Mesh>,
    gap: Handle<Mesh>,
    halo: Handle<Mesh>,
    ring_color: Handle<ColorMaterial>,
    background: Handle<ColorMaterial>,
    halo_color: Handle<ColorMaterial>,
    font: Handle<Font>,
}

/// 当前画面对应的运行、轮次与动画进度。
#[derive(Resource, Default)]
struct Playback {
    run: Option<(u64, usize)>,
    round: u64,
    progress: f32,
    duration: f32,
}

pub struct WorldViewPlugin;

impl Plugin for WorldViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Playback>()
            .add_systems(Startup, setup)
            .add_systems(Update, (rebuild, layout).chain().in_set(FrameSet::SyncEntities))
            .add_systems(Update, (animate, draw_edges, interact).chain().in_set(FrameSet::Animate));
    }
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut fonts: ResMut<Assets<Font>>,
) {
    commands.spawn(Camera2d);
    let mut shapes = |r: f32| {
        [
            meshes.add(Circle::new(r * 0.92)),
            meshes.add(Rectangle::new(r * 1.6, r * 1.6)),
            meshes.add(RegularPolygon::new(r, 3)),
            meshes.add(RegularPolygon::new(r, 6)),
        ]
    };
    let (large, small) = (shapes(15.0), shapes(7.0));
    commands.insert_resource(Assets2d {
        shapes: large,
        small,
        colors: theme::KIND.map(|c| materials.add(theme::bevy(c))),
        ring: meshes.add(Annulus::new(NODE - 3.0, NODE)),
        gap: meshes.add(Circle::new(11.0)),
        halo: meshes.add(Annulus::new(NODE + 5.0, NODE + 8.0)),
        ring_color: materials.add(theme::bevy(theme::DIM)),
        background: materials.add(theme::BACKGROUND),
        halo_color: materials.add(theme::bevy(theme::ACCENT)),
        font: fonts.add(Font::from_bytes(theme::FONT.to_vec())),
    });
}

/// 切换运行时重建全部可视实体。
fn rebuild(
    mut commands: Commands,
    bridge: Res<Bridge>,
    assets: Res<Assets2d>,
    mut playback: ResMut<Playback>,
    old: Query<Entity, With<Belongs>>,
) {
    let view = &bridge.current().view;
    let key = Some((view.generation, view.run.agents.len()));
    if playback.run == key {
        return;
    }
    old.iter().for_each(|e| commands.entity(e).despawn());
    *playback = Playback { run: key, round: view.displayed_round, progress: 1.0, duration: 0.0 };
    for (i, spec) in view.run.agents.iter().enumerate() {
        let target = spec.target.index();
        commands
            .spawn((Node(i), Belongs, Transform::default(), Visibility::default()))
            .with_children(|node| {
                let at = |x: f32, y: f32, z: f32| Transform::from_xyz(x, y, z);
                node.spawn((
                    Mesh2d(assets.ring.clone()),
                    MeshMaterial2d(assets.ring_color.clone()),
                    at(0.0, 0.0, 1.0),
                ));
                node.spawn((
                    Mesh2d(assets.gap.clone()),
                    MeshMaterial2d(assets.background.clone()),
                    at(0.0, NODE - 1.0, 2.0),
                ));
                node.spawn((
                    Mesh2d(assets.small[target].clone()),
                    MeshMaterial2d(assets.colors[target].clone()),
                    at(0.0, NODE - 1.0, 3.0),
                ));
                node.spawn((
                    Halo(i),
                    Mesh2d(assets.halo.clone()),
                    MeshMaterial2d(assets.halo_color.clone()),
                    at(0.0, 0.0, 1.0),
                    Visibility::Hidden,
                ));
                node.spawn((
                    Text2d::new(format!("{} · 组{}", spec.id, spec.group)),
                    TextFont {
                        font: assets.font.clone().into(),
                        font_size: 13.0.into(),
                        ..default()
                    },
                    TextColor(theme::bevy(theme::DIM)),
                    at(0.0, -NODE - 14.0, 3.0),
                ));
            });
        commands.spawn((
            Token(i),
            Belongs,
            Mesh2d(assets.shapes[0].clone()),
            MeshMaterial2d(assets.colors[0].clone()),
            Transform::from_xyz(0.0, 0.0, 10.0),
        ));
    }
    for i in 0..view.run.agents.len() / 2 {
        commands.spawn((
            Edge(i),
            Belongs,
            Sprite::from_color(Color::WHITE, Vec2::ONE),
            Transform::from_xyz(0.0, 0.0, 0.0),
            Visibility::Hidden,
        ));
    }
}

/// 中央区域较小时按相邻节点间距缩小图形，避免重叠。
fn zoom(stage: &Stage, window: &Window, count: usize) -> f32 {
    let gap = seat(stage, window, 0, count).distance(seat(stage, window, 1, count));
    (gap / (2.0 * NODE + 34.0)).clamp(0.3, 1.0)
}

/// 面板围出的矩形 → 世界坐标。默认相机下一个世界单位等于一个逻辑像素。
fn seat(stage: &Stage, window: &Window, index: usize, count: usize) -> Vec2 {
    let half = Vec2::new(window.width(), window.height()) / 2.0;
    let center = Vec2::new(stage.rect.center().x - half.x, half.y - stage.rect.center().y);
    let margin = NODE + 30.0;
    let radius = Vec2::new(
        (stage.rect.width() / 2.0 - margin).max(40.0),
        (stage.rect.height() / 2.0 - margin).max(40.0),
    );
    // 环形，但在扁平窗口里允许横向略微拉开
    let radius = radius.min(Vec2::splat(radius.min_element() * 1.35));
    let angle = std::f32::consts::FRAC_PI_2 - std::f32::consts::TAU * index as f32 / count as f32;
    center + radius * Vec2::from_angle(angle)
}

fn layout(
    bridge: Res<Bridge>,
    stage: Res<Stage>,
    window: Single<&Window>,
    selection: Res<Selection>,
    mut nodes: Query<(&Node, &mut Transform)>,
    mut halos: Query<(&Halo, &mut Visibility)>,
) {
    let agents = &bridge.current().view.run.agents;
    for (node, mut transform) in &mut nodes {
        transform.translation = seat(&stage, &window, node.0, agents.len()).extend(1.0);
        transform.scale = Vec3::splat(zoom(&stage, &window, agents.len()));
    }
    for (halo, mut visibility) in &mut halos {
        let chosen = agents.get(halo.0).is_some_and(|a| a.id == selection.agent);
        *visibility = if chosen { Visibility::Inherited } else { Visibility::Hidden };
    }
}

fn index_of(view: &WorldView, id: AgentId) -> Option<usize> {
    view.run.agents.iter().position(|a| a.id == id)
}

/// 该轮每人是否成交、是否消费。
fn outcome(view: &WorldView, r: &RoundRecord) -> (Vec<bool>, Vec<bool>) {
    let n = view.run.agents.len();
    let (mut traded, mut ate) = (vec![false; n], vec![false; n]);
    for e in &r.events {
        match &e.kind {
            EventKind::Exchanged { agents, .. } => {
                agents.iter().filter_map(|&a| index_of(view, a)).for_each(|i| traded[i] = true);
            }
            EventKind::Consumed { agent, .. } => {
                index_of(view, *agent).into_iter().for_each(|i| ate[i] = true);
            }
            _ => {}
        }
    }
    (traded, ate)
}

/// 只播放已结算的事件：换手 → 消费离场 → 补货入场。插值位置从不写回模拟。
fn animate(
    bridge: Res<Bridge>,
    assets: Res<Assets2d>,
    stage: Res<Stage>,
    window: Single<&Window>,
    time: Res<Time>,
    mut playback: ResMut<Playback>,
    mut tokens: Query<(&Token, &mut Transform, &mut Mesh2d, &mut MeshMaterial2d<ColorMaterial>)>,
) {
    let slot = bridge.current();
    let view: &Arc<WorldView> = &slot.view;
    if playback.round != view.displayed_round {
        // 只有连续前进一轮才播放，跳转和快进直接显示结果
        let next = view.displayed_round == playback.round + 1 && slot.animated();
        playback.duration = match slot.speed {
            Speed::Rate(r) if view.running => (0.8 / r).min(0.9),
            _ => 0.9,
        };
        playback.progress = if next { 0.0 } else { 1.0 };
        playback.round = view.displayed_round;
    }
    if playback.progress < 1.0 {
        let step = time.delta_secs() / playback.duration.max(0.01);
        playback.progress = (playback.progress + step).min(1.0);
    }
    let t = playback.progress;
    let n = view.run.agents.len();
    let at = |i: usize| seat(&stage, &window, i, n);
    let done = view.record.as_ref().map(|r| (r, outcome(view, r)));
    for (token, mut transform, mut mesh, mut material) in &mut tokens {
        let i = token.0;
        let Some(held) = view.held.get(i) else { continue };
        let (mut position, mut scale, mut kind) = (at(i), 1.0f32, held.kind);
        if t < 1.0
            && let Some((record, (traded, ate))) = &done
            && let (Some(choice), Some(partner)) = (record.choices.get(i), record.partner(i))
        {
            let ease = |a: f32, b: f32| smooth(((t - a) / (b - a)).clamp(0.0, 1.0));
            if t < 0.5 {
                kind = choice.obs.own;
                if traded[i] {
                    position = at(i).lerp(at(partner), ease(0.0, 0.5));
                }
            } else if ate[i] && t < 0.75 {
                kind = choice.obs.shown;
                scale = 1.0 - ease(0.5, 0.75);
            } else if ate[i] {
                scale = ease(0.75, 1.0);
            }
        }
        transform.translation = position.extend(10.0);
        transform.scale = Vec3::splat((scale * zoom(&stage, &window, n)).max(0.001));
        mesh.set_if_neq(Mesh2d(assets.shapes[kind.index()].clone()));
        material.set_if_neq(MeshMaterial2d(assets.colors[kind.index()].clone()));
    }
}

fn smooth(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// 配对线：成交为绿，至少一方拒绝为暗红，同类物品为灰。
fn draw_edges(
    bridge: Res<Bridge>,
    stage: Res<Stage>,
    window: Single<&Window>,
    mut edges: Query<(&Edge, &mut Transform, &mut Sprite, &mut Visibility)>,
) {
    let view = &bridge.current().view;
    let record = view.record.as_ref();
    let traded = record.map(|r| outcome(view, r).0);
    for (edge, mut transform, mut sprite, mut visibility) in &mut edges {
        let pair = record.and_then(|r| r.pairs.get(edge.0).map(|p| (r, *p)));
        let (Some((record, [a, b])), Some(traded)) = (pair, &traded) else {
            *visibility = Visibility::Hidden;
            continue;
        };
        *visibility = Visibility::Inherited;
        let n = view.run.agents.len();
        let (from, to) = (seat(&stage, &window, a, n), seat(&stage, &window, b, n));
        let along = to - from;
        // 线只画到节点边缘
        let length = (along.length() - 2.0 * (NODE + 4.0) * zoom(&stage, &window, n)).max(0.0);
        let same = record.choices[a].obs.own == record.choices[a].obs.shown;
        let (color, width) = match (traded[a], same) {
            (true, _) => (theme::bevy(theme::GOOD), 3.0),
            (_, true) => (theme::bevy(theme::FAINT), 1.5),
            _ => (theme::bevy(theme::BAD).with_alpha(0.55), 1.5),
        };
        sprite.color = color;
        sprite.custom_size = Some(Vec2::new(length, width));
        transform.translation = ((from + to) / 2.0).extend(0.0);
        transform.rotation = Quat::from_rotation_z(along.to_angle());
    }
}

/// 点选居民，拖动平移，滚轮缩放，双击空白复位。指针在面板上时全部忽略。
#[allow(clippy::too_many_arguments)]
fn interact(
    bridge: Res<Bridge>,
    stage: Res<Stage>,
    window: Single<&Window>,
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    camera: Single<(&Camera, &GlobalTransform, &mut Transform, &mut Projection)>,
    mut selection: ResMut<Selection>,
    mut last_click: Local<f32>,
    mut dragging: Local<bool>,
) {
    let (camera, global, mut transform, mut projection) = camera.into_inner();
    let Projection::Orthographic(lens) = &mut *projection else { return };
    if buttons.just_released(MouseButton::Left) {
        *dragging = false;
    }
    if *dragging {
        let delta = motion.delta * lens.scale / window.scale_factor();
        transform.translation += Vec3::new(-delta.x, delta.y, 0.0);
    }
    if !stage.pointer_free {
        return;
    }
    if scroll.delta.y != 0.0 {
        lens.scale = (lens.scale * 0.9f32.powf(scroll.delta.y.clamp(-3.0, 3.0))).clamp(0.4, 2.5);
    }
    if !buttons.just_pressed(MouseButton::Left) {
        return;
    }
    let Some(cursor) = window.cursor_position() else { return };
    let Ok(point) = camera.viewport_to_world_2d(global, cursor) else { return };
    let agents = &bridge.current().view.run.agents;
    let reach = (NODE + 6.0) * zoom(&stage, &window, agents.len());
    let hit = (0..agents.len())
        .find(|&i| seat(&stage, &window, i, agents.len()).distance(point) <= reach);
    if let Some(i) = hit {
        selection.choose(agents[i].id);
        return;
    }
    *dragging = true;
    let now = time.elapsed_secs();
    if now - *last_click < 0.35 {
        transform.translation = Vec3::new(0.0, 0.0, transform.translation.z);
        lens.scale = 1.0;
    }
    *last_click = now;
}
