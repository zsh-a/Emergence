//! 资源点：每件存货一个实体，被采走就收起；麦田枯掉后留下枯秆。

use crate::island::{Grow, Kit};
use crate::land::{self, hash};
use crate::record::{Record, SITE_CAP};
use crate::shapes;
use crate::view::Clock;
use bevy::prelude::*;
use std::f32::consts::TAU;

/// 某个资源点的第几件存货。
#[derive(Component)]
pub struct Unit {
    site: usize,
    index: usize,
    size: f32,
}

/// 采完之后露出的茬、桩或碎石；资源点不在时收起。
#[derive(Component)]
pub struct Base(usize);

/// 枯掉之后的样子。
#[derive(Component)]
pub struct Dead(usize);

#[derive(Resource)]
pub struct Crops {
    wheat: Handle<Mesh>,
    withered: Handle<Mesh>,
    trees: [Handle<Mesh>; 3],
    rocks: [[Handle<Mesh>; 4]; 2],
    left: [Handle<Mesh>; 3],
}

impl Crops {
    pub fn new(meshes: &mut Assets<Mesh>) -> Self {
        Self {
            wheat: meshes.add(shapes::wheat()),
            withered: meshes.add(shapes::withered()),
            trees: std::array::from_fn(|v| meshes.add(shapes::tree(v))),
            rocks: std::array::from_fn(|g| {
                std::array::from_fn(|v| meshes.add(shapes::rock(g + 2, v)))
            }),
            left: [shapes::stubble(), shapes::stump(), shapes::rubble()].map(|m| meshes.add(m)),
        }
    }
}

/// 一格里六棵树的位置。
const TREES: [(f32, f32); SITE_CAP] =
    [(-0.28, -0.24), (0.27, -0.28), (0.02, 0.02), (-0.3, 0.29), (0.3, 0.26), (0.02, -0.42)];

/// 给记录里新出现的资源点备好实体。
#[allow(clippy::type_complexity)]
pub fn raise(
    mut commands: Commands,
    record: Res<Record>,
    crops: Res<Crops>,
    kit: Res<Kit>,
    old: Query<Entity, Or<(With<Unit>, With<Base>, With<Dead>)>>,
    mut ready: Local<(usize, usize)>,
) {
    if ready.0 != record.run {
        old.iter().for_each(|e| commands.entity(e).despawn());
        *ready = (record.run, 0);
    }
    for (site, s) in record.sites.iter().enumerate().skip(ready.1) {
        let [x, y] = s.pos.map(f32::from);
        // 开局就有的直接立好，后来的从地里长出来
        let begin = if s.from == 0 { 1.0 } else { 0.0 };
        for (index, spot) in TREES.into_iter().enumerate() {
            let r = |k: usize| hash((site * 7 + index) as f32, k as f32 * 3.7);
            let (dx, dy, turn, size, mesh) = match s.good {
                0 => (-0.36 + index as f32 * 0.145, 0.0, 0.0, 1.0, crops.wheat.clone()),
                1 => {
                    let (a, b) = spot;
                    let shake = |k| (r(k) - 0.5) * 0.1;
                    let tree = crops.trees[(r(5) * 3.0) as usize % 3].clone();
                    (a + shake(1), b + shake(2), r(3) * TAU, 0.8 + r(4) * 0.4, tree)
                }
                good => {
                    let a = index as f32 / 6.0 * TAU + r(1) * 0.8;
                    let out = if index == 0 { 0.0 } else { 0.27 };
                    let size = 0.34 + r(2) * 0.08 + if index == 0 { 0.12 } else { 0.0 };
                    let rock = crops.rocks[good - 2][(r(4) * 4.0) as usize % 4].clone();
                    (a.cos() * out, a.sin() * out, r(3) * TAU, size, rock)
                }
            };
            let at = Transform::from_translation(land::on(x + dx, y + dy))
                .with_rotation(Quat::from_rotation_y(turn));
            let part = |mesh: &Handle<Mesh>, size: f32| {
                let paint = MeshMaterial3d(kit.paint.clone());
                (Grow(size), Mesh3d(mesh.clone()), paint, at.with_scale(Vec3::splat(size)))
            };
            commands.spawn((Base(site), part(&crops.left[s.good.min(2)], begin)));
            commands.spawn((Unit { site, index, size }, part(&mesh, begin * size)));
            if s.good == 0 {
                commands.spawn((Dead(site), part(&crops.withered, 0.0)));
            }
        }
    }
    ready.1 = record.sites.len();
}

/// 显示的时段变化或玩家动过手之后，让资源点与那一帧一致。
#[allow(clippy::type_complexity)]
pub fn sync(
    record: Res<Record>,
    clock: Res<Clock>,
    mut units: Query<(&Unit, &mut Grow), (Without<Base>, Without<Dead>)>,
    mut bases: Query<(&Base, &mut Grow), Without<Dead>>,
    mut dead: Query<(&Dead, &mut Grow)>,
    mut done: Local<Option<[usize; 3]>>,
) {
    let now = clock.shown();
    let key = Some([record.run, now, record.acts.len()]);
    if *done == key {
        return;
    }
    *done = key;
    let shown = |yes: bool| f32::from(u8::from(yes));
    for (unit, mut grow) in &mut units {
        grow.0 = shown(unit.index < record.left(unit.site, now)) * unit.size;
    }
    for (base, mut grow) in &mut bases {
        grow.0 = shown(record.sites[base.0].alive(now));
    }
    for (old, mut grow) in &mut dead {
        let site = &record.sites[old.0];
        // 同一格重新种上之后，枯秆让位
        let again = record.sites.iter().any(|s| s.pos == site.pos && s.alive(now));
        grow.0 = shown(now >= site.until && !again);
    }
}
