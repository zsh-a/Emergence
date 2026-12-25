//! 岛上的物件：资源点、成交处的灯、共同库存和投料台。

use crate::land::{self, Footprints, Land, edge, hash};
use crate::record::{Record, SITE_CAP};
use crate::shapes;
use crate::view::{Clock, TimeSet, Tints};
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use std::collections::HashMap;
use std::f32::consts::TAU;

/// 平滑长到目标大小；目标为 0 时收起。
#[derive(Component)]
pub struct Grow(pub f32);

/// 某个资源点的第几件存货。
#[derive(Component)]
struct Unit {
    site: usize,
    index: usize,
    size: f32,
}

#[derive(Component)]
struct Lamp([u8; 2]);
#[derive(Component)]
struct Bulb([u8; 2]);
/// 灯的亮度系数，天黑后才照亮地面。
#[derive(Component)]
pub struct Glow(pub f32);
#[derive(Component)]
struct Surf;

/// 会出现、消失的物件：同一个键代表同一件东西。
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
enum Thing {
    Tent([u8; 2]),
    Goods { pos: [u8; 2], slot: usize, good: usize },
    Bench { pos: [u8; 2], inputs: usize },
}

#[derive(Resource)]
pub struct Kit {
    pub paint: Handle<StandardMaterial>,
    pub items: [Handle<Mesh>; 5],
    tent: Handle<Mesh>,
    benches: [Handle<Mesh>; 4],
}

pub struct IslandPlugin;

impl Plugin for IslandPlugin {
    fn build(&self, app: &mut App) {
        // 其他启动系统要用到共用的材质与网格
        app.add_systems(PreStartup, setup)
            .add_systems(Update, (sync, grow, surf).chain().after(TimeSet));
    }
}

fn setup(
    mut commands: Commands,
    record: Res<Record>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let paint = materials.add(StandardMaterial {
        perceptual_roughness: 0.95,
        reflectance: 0.1,
        ..default()
    });
    let flat =
        |m: &mut Assets<StandardMaterial>| m.add(StandardMaterial { unlit: true, ..default() });
    let tints = Tints {
        sea: flat(&mut materials),
        shoal: flat(&mut materials),
        glow: flat(&mut materials),
    };
    let ground = Land::new(&mut meshes);
    commands.spawn((Mesh3d(ground.mesh.clone()), MeshMaterial3d(paint.clone())));
    commands.insert_resource(ground);
    let sea = meshes.add(Plane3d::default().mesh().size(400.0, 400.0));
    commands.spawn((
        Mesh3d(sea),
        MeshMaterial3d(tints.sea.clone()),
        Transform::from_xyz(7.5, -0.09, 7.5),
        NotShadowCaster,
    ));
    commands.spawn((
        Surf,
        Mesh3d(meshes.add(land::shoal().mesh())),
        MeshMaterial3d(tints.shoal.clone()),
        Transform::from_xyz(7.5, -0.06, 7.5),
        NotShadowCaster,
    ));

    resources(&mut commands, &record, &mut meshes, &paint);
    lamps(&mut commands, &record, &mut meshes, &paint, &tints);
    let tufts = [false, true].map(|east| meshes.add(shapes::tuft(east)));
    for i in 0..420 {
        let r = |k: f32| -1.6 + hash(i as f32, k) * 18.2;
        let (x, y) = (r(3.0), r(8.0));
        if edge(x, y) > 0.06 {
            commands.spawn((
                Mesh3d(tufts[usize::from(x > 8.0)].clone()),
                MeshMaterial3d(paint.clone()),
                Transform::from_translation(land::on(x, y)),
            ));
        }
    }
    commands.insert_resource(Kit {
        items: std::array::from_fn(|g| meshes.add(shapes::item(g))),
        tent: meshes.add(shapes::tent()),
        benches: std::array::from_fn(|n| meshes.add(shapes::bench(n))),
        paint,
    });
    commands.insert_resource(tints);
}

/// 一格里六棵树的位置。
const TREES: [(f32, f32); SITE_CAP] =
    [(-0.28, -0.24), (0.27, -0.28), (0.02, 0.02), (-0.3, 0.29), (0.3, 0.26), (0.02, -0.42)];

/// 每件存货一个实体：被采走就收起，露出底下的茬、桩或碎石。
fn resources(
    commands: &mut Commands,
    record: &Record,
    meshes: &mut Assets<Mesh>,
    paint: &Handle<StandardMaterial>,
) {
    let wheat = meshes.add(shapes::wheat());
    let trees: [_; 3] = std::array::from_fn(|v| meshes.add(shapes::tree(v)));
    let rocks: [[_; 4]; 2] =
        std::array::from_fn(|g| std::array::from_fn(|v| meshes.add(shapes::rock(g + 2, v))));
    let left = [shapes::stubble(), shapes::stump(), shapes::rubble()].map(|m| meshes.add(m));
    for (site, s) in record.sites.iter().enumerate() {
        let [x, y] = s.pos.map(f32::from);
        for (index, spot) in TREES.into_iter().enumerate() {
            let r = |k: usize| hash((site * 7 + index) as f32, k as f32 * 3.7);
            let (dx, dy, turn, size, mesh) = match s.good {
                0 => (-0.36 + index as f32 * 0.145, 0.0, 0.0, 1.0, wheat.clone()),
                1 => {
                    let (a, b) = spot;
                    let shake = |k| (r(k) - 0.5) * 0.1;
                    let tree = trees[(r(5) * 3.0) as usize % 3].clone();
                    (a + shake(1), b + shake(2), r(3) * TAU, 0.8 + r(4) * 0.4, tree)
                }
                good => {
                    let a = index as f32 / 6.0 * TAU + r(1) * 0.8;
                    let out = if index == 0 { 0.0 } else { 0.27 };
                    let size = 0.34 + r(2) * 0.08 + if index == 0 { 0.12 } else { 0.0 };
                    let rock = rocks[good - 2][(r(4) * 4.0) as usize % 4].clone();
                    (a.cos() * out, a.sin() * out, r(3) * TAU, size, rock)
                }
            };
            let at = Transform::from_translation(land::on(x + dx, y + dy))
                .with_rotation(Quat::from_rotation_y(turn));
            commands.spawn((
                Mesh3d(left[s.good.min(2)].clone()),
                MeshMaterial3d(paint.clone()),
                at,
            ));
            commands.spawn((
                Unit { site, index, size },
                Grow(size),
                Mesh3d(mesh),
                MeshMaterial3d(paint.clone()),
                at.with_scale(Vec3::splat(size)),
            ));
        }
    }
}

/// 记录里每个成交过的格子备一盏灯，到第一次成交时才立起来。
fn lamps(
    commands: &mut Commands,
    record: &Record,
    meshes: &mut Assets<Mesh>,
    paint: &Handle<StandardMaterial>,
    tints: &Tints,
) {
    let (post, bulb) = (meshes.add(shapes::lamp_post()), meshes.add(shapes::lamp_bulb()));
    let mut spots: Vec<_> = record.trades(record.last()).collect();
    spots.sort_unstable();
    spots.dedup();
    for pos in spots {
        let [x, y] = pos.map(f32::from);
        commands
            .spawn((
                Lamp(pos),
                Grow(0.0),
                Mesh3d(post.clone()),
                MeshMaterial3d(paint.clone()),
                Transform::from_translation(land::on(x + 0.4, y - 0.4)).with_scale(Vec3::ZERO),
            ))
            .with_children(|lamp| {
                lamp.spawn((
                    Bulb(pos),
                    Grow(0.0),
                    Mesh3d(bulb.clone()),
                    MeshMaterial3d(tints.glow.clone()),
                    Transform::from_xyz(0.0, 0.67, 0.0).with_scale(Vec3::ZERO),
                    NotShadowCaster,
                ));
                lamp.spawn((
                    Bulb(pos),
                    Glow(0.0),
                    PointLight {
                        color: Color::srgb_u8(255, 210, 122),
                        intensity: 0.0,
                        range: 4.2,
                        radius: 0.05,
                        shadow_maps_enabled: false,
                        ..default()
                    },
                    Transform::from_xyz(0.0, 0.95, 0.0),
                ));
            });
    }
}

/// 只在显示的时段变化时，让物件与那一帧一致。
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync(
    mut commands: Commands,
    record: Res<Record>,
    clock: Res<Clock>,
    kit: Res<Kit>,
    ground: Res<Land>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut units: Query<(&Unit, &mut Grow), (Without<Lamp>, Without<Bulb>)>,
    mut posts: Query<(&Lamp, &mut Grow), Without<Bulb>>,
    mut bulbs: Query<(&Bulb, Option<&mut Grow>, Option<&mut Glow>)>,
    mut things: Local<HashMap<Thing, Entity>>,
    mut done: Local<Option<usize>>,
) {
    let now = clock.shown();
    if *done == Some(now) {
        return;
    }
    *done = Some(now);
    let frame = &record.frames[now];
    ground.repaint(&mut meshes, &Footprints::new(&record, now));
    for (unit, mut grow) in &mut units {
        grow.0 = if unit.index < frame.sites[unit.site] { unit.size } else { 0.0 };
    }

    let mut deals: HashMap<[u8; 2], u32> = HashMap::new();
    record.trades(now).for_each(|pos| *deals.entry(pos).or_default() += 1);
    let count = |pos: &[u8; 2]| deals.get(pos).copied().unwrap_or(0);
    let bright = |pos: &[u8; 2]| match count(pos) {
        0 => 0.0,
        n => (0.35 + n as f32 * 0.16).min(1.0),
    };
    for (lamp, mut grow) in &mut posts {
        grow.0 = if count(&lamp.0) > 0 { 1.0 } else { 0.0 };
    }
    for (bulb, grow, glow) in &mut bulbs {
        let b = bright(&bulb.0);
        if let Some(mut grow) = grow {
            grow.0 = if b > 0.0 { 0.16 + b * 0.09 } else { 0.0 };
        }
        if let Some(mut glow) = glow {
            glow.0 = b;
        }
    }

    let mut wanted: HashMap<Thing, (Handle<Mesh>, Vec3, f32)> = HashMap::new();
    for pool in &frame.pools {
        let [x, y] = pool.pos.map(f32::from);
        wanted.insert(Thing::Tent(pool.pos), (kit.tent.clone(), land::on(x, y), 1.0));
        // 每种最多画 4 件，总共 6 件
        let goods = (0..5).flat_map(|g| std::iter::repeat_n(g, pool.stock[g].min(4) as usize));
        for (slot, good) in goods.take(6).enumerate() {
            let (a, b) = ((slot % 3) as f32 * 0.26 - 0.26, (slot / 3) as f32 * 0.32 - 0.16);
            let key = Thing::Goods { pos: pool.pos, slot, good };
            wanted.insert(key, (kit.items[good].clone(), land::on(x + a, y + b), 0.24));
        }
    }
    for b in &frame.benches {
        let [x, y] = b.pos.map(f32::from);
        let inputs = b.inputs.min(3);
        let mesh = kit.benches[inputs].clone();
        wanted
            .insert(Thing::Bench { pos: b.pos, inputs }, (mesh, land::on(x - 0.05, y + 0.33), 1.0));
    }
    things.retain(|key, entity| {
        let keep = wanted.remove(key).is_some();
        if !keep {
            commands.entity(*entity).despawn();
        }
        keep
    });
    for (key, (mesh, at, size)) in wanted {
        let entity = commands
            .spawn((
                Grow(size),
                Mesh3d(mesh),
                MeshMaterial3d(kit.paint.clone()),
                Transform::from_translation(at).with_scale(Vec3::ZERO),
            ))
            .id();
        things.insert(key, entity);
    }
}

fn grow(time: Res<Time>, mut all: Query<(&Grow, &mut Transform, &mut Visibility)>) {
    let k = 1.0 - (-time.delta_secs() * 7.0).exp();
    for (goal, mut transform, mut visibility) in &mut all {
        let now = transform.scale.x;
        if now == goal.0 && now > 0.0 {
            continue;
        }
        let next = if (now - goal.0).abs() < 0.004 { goal.0 } else { now.lerp(goal.0, k) };
        transform.scale = Vec3::splat(next);
        // 缩放为 0 的物体不参与绘制
        let show = if next > 0.0 { Visibility::Inherited } else { Visibility::Hidden };
        visibility.set_if_neq(show);
    }
}

fn surf(time: Res<Time>, mut ring: Single<&mut Transform, With<Surf>>) {
    let s = 1.0 + (time.elapsed_secs() * 0.7).sin() * 0.006;
    ring.scale = vec3(s, 1.0, s);
}
