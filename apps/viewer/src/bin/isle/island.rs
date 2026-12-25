//! 岛上的物件：成交处的灯、共同库存和投料台。

use crate::fields;
use crate::land::{self, Footprints, Land, edge, hash};
use crate::record::Record;
use crate::shapes;
use crate::view::{Clock, TimeSet, Tints};
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};

/// 平滑长到目标大小；目标为 0 时收起。
#[derive(Component)]
pub struct Grow(pub f32);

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
    post: Handle<Mesh>,
    bulb: Handle<Mesh>,
}

pub struct IslandPlugin;

impl Plugin for IslandPlugin {
    fn build(&self, app: &mut App) {
        // 其他启动系统要用到共用的材质与网格
        app.add_systems(PreStartup, setup).add_systems(
            Update,
            (raise, fields::raise, sync, fields::sync, grow, surf).chain().after(TimeSet),
        );
    }
}

fn setup(
    mut commands: Commands,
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

    commands.insert_resource(fields::Crops::new(&mut meshes));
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
        post: meshes.add(shapes::lamp_post()),
        bulb: meshes.add(shapes::lamp_bulb()),
        paint,
    });
    commands.insert_resource(tints);
}

/// 每个成交过的格子备一盏灯，到第一次成交时才立起来。
fn raise(
    mut commands: Commands,
    record: Res<Record>,
    kit: Res<Kit>,
    tints: Res<Tints>,
    old: Query<Entity, With<Lamp>>,
    mut spots: Local<HashSet<[u8; 2]>>,
    mut seen: Local<(usize, usize)>,
) {
    if seen.0 != record.run {
        old.iter().for_each(|e| commands.entity(e).despawn());
        spots.clear();
        *seen = (record.run, 0);
    }
    for pos in record.trades(seen.1..record.frames.len()) {
        if !spots.insert(pos) {
            continue;
        }
        let [x, y] = pos.map(f32::from);
        commands
            .spawn((
                Lamp(pos),
                Grow(0.0),
                Mesh3d(kit.post.clone()),
                MeshMaterial3d(kit.paint.clone()),
                Transform::from_translation(land::on(x + 0.4, y - 0.4)).with_scale(Vec3::ZERO),
            ))
            .with_children(|lamp| {
                lamp.spawn((
                    Bulb(pos),
                    Grow(0.0),
                    Mesh3d(kit.bulb.clone()),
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
    seen.1 = record.frames.len();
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
    mut posts: Query<(&Lamp, &mut Grow), Without<Bulb>>,
    mut bulbs: Query<(&Bulb, Option<&mut Grow>, Option<&mut Glow>)>,
    mut things: Local<HashMap<Thing, Entity>>,
    mut done: Local<Option<(usize, usize)>>,
) {
    let now = clock.shown();
    if *done == Some((record.run, now)) {
        return;
    }
    *done = Some((record.run, now));
    let frame = &record.frames[now];
    ground.repaint(&mut meshes, &Footprints::new(&record, now));

    let mut deals: HashMap<[u8; 2], u32> = HashMap::new();
    record.trades(0..now + 1).for_each(|pos| *deals.entry(pos).or_default() += 1);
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
