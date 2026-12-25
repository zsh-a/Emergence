//! 居民的站位、走动和手里的动作，全部由记录与当前时间算出。

use crate::island::Kit;
use crate::land;
use crate::record::{Event, Record};
use crate::shapes;
use crate::view::{Clock, Selected, TimeSet, WALK, screen_axes};
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use std::f32::consts::PI;

/// 选中居民时，足迹回溯的时段数
const TRAIL: usize = 17;
const DOTS: usize = 200;
const SIZE: f32 = 1.45;

pub struct Pose {
    pub at: Vec2,
    /// 走路时身体抬起的高度
    hop: f32,
    toward: Vec2,
}

/// 每一帧每个人站在哪、面朝哪。
#[derive(Resource)]
pub struct Staging {
    spots: Vec<Vec<Vec2>>,
    facing: Vec<Vec<Vec2>>,
}

impl Staging {
    pub fn new(record: &Record) -> Self {
        let mut all = Self { spots: Vec::new(), facing: Vec::new() };
        all.extend(record);
        all
    }

    /// 补上记录里新增的帧。
    pub fn extend(&mut self, record: &Record) {
        let Self { spots, facing } = self;
        for k in spots.len()..record.frames.len() {
            spots.push(spread(&record.frames[k].people));
            if k == 0 {
                // 默认面朝镜头
                facing.push(vec![Vec2::ONE; spots[0].len()]);
                continue;
            }
            let mut now: Vec<_> = facing[k - 1].clone();
            for (i, dir) in now.iter_mut().enumerate() {
                if record.frames[k].people[i] != record.frames[k - 1].people[i] {
                    *dir = spots[k][i] - spots[k - 1][i];
                }
            }
            for e in &record.frames[k].events {
                if let Event::Traded { from, to, .. } = e {
                    now[*from] = spots[k][*to] - spots[k][*from];
                    now[*to] = -now[*from];
                }
            }
            facing.push(now);
        }
    }

    pub fn pose(&self, id: usize, (k, f): (usize, f32)) -> Pose {
        let (a, b) = (self.spots[k][id], self.spots[k + 1][id]);
        // 各人起步略有先后
        let start = land::hash(id as f32, k as f32) * 0.12;
        let p = ((f - start) / (WALK - 0.12)).clamp(0.0, 1.0);
        let far = a.distance(b);
        if far > 0.0 && p < 1.0 {
            let ease = p * p * (3.0 - 2.0 * p);
            // 只是在原地让一让时，不转身也不迈步
            let steps = far > 0.6;
            let toward = if steps && p > 0.0 { b - a } else { self.facing[k][id] };
            let hop = if steps { (p * PI * 5.0).sin().abs() * 0.07 } else { 0.0 };
            Pose { at: a.lerp(b, ease), hop, toward }
        } else {
            Pose { at: b, hop: 0.0, toward: self.facing[k + 1][id] }
        }
    }

    pub fn head(&self, id: usize, phase: (usize, f32)) -> Vec3 {
        let at = self.pose(id, phase).at;
        land::on(at.x, at.y) + Vec3::Y * 0.67 * SIZE
    }
}

/// 斜着看时，前后两格的人会叠在一起，所以按画面上的距离把人推开，但不离开自己的格子。
fn spread(cells: &[[u8; 2]]) -> Vec<Vec2> {
    let (right, down) = screen_axes();
    // 略靠近镜头，站在资源前面而不是里面
    let home: Vec<_> =
        cells.iter().map(|c| Vec2::from(c.map(f32::from)) + Vec2::splat(0.2)).collect();
    let mut at: Vec<_> = home
        .iter()
        .enumerate()
        .map(|(i, h)| h + (vec2(land::hash(i as f32, 1.0), land::hash(i as f32, 2.0)) - 0.5) * 0.1)
        .collect();
    // 画面坐标：一个人约宽 0.5、高 0.9，前后允许遮住一部分
    let screen = |v: Vec2| {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        vec2((v.x - v.y) * s / 0.55, (v.x + v.y) * s * 0.545 / 0.62)
    };
    for _ in 0..40 {
        for i in 0..at.len() {
            for j in i + 1..at.len() {
                let d = screen(at[i] - at[j]);
                let gap = d.length();
                if gap < 1.0 {
                    let push = d.normalize_or(Vec2::X) * (1.0 - gap) * 0.25;
                    let by = right * push.x * 0.55 + down * push.y * 0.62;
                    at[i] += by;
                    at[j] -= by;
                }
            }
        }
        for (p, h) in at.iter_mut().zip(&home) {
            *p = p.clamp(h - 0.42, h + 0.32);
        }
    }
    at
}

#[derive(Component)]
struct Person(usize);
#[derive(Component)]
struct Carried(usize);
#[derive(Component)]
struct Ring;
#[derive(Component)]
struct Dot(usize);

#[derive(Clone, Copy)]
enum End {
    Hands(usize),
    Mouth(usize),
    Ground(Vec3),
}

/// 飞在空中的一件物品。
#[derive(Component)]
struct Flight {
    from: End,
    to: End,
    /// 在做事阶段中的起止
    during: (f32, f32),
    arc: f32,
}

pub struct PeoplePlugin;

impl Plugin for PeoplePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup)
            .add_systems(Update, (stand, carry, launch, fly, trail).chain().after(TimeSet));
    }
}

fn setup(
    mut commands: Commands,
    staging: Res<Staging>,
    kit: Res<Kit>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for id in 0..staging.spots[0].len() {
        commands
            .spawn((
                Person(id),
                Mesh3d(meshes.add(shapes::person(id))),
                MeshMaterial3d(kit.paint.clone()),
                Transform::from_scale(Vec3::splat(SIZE)),
            ))
            .with_children(|body| {
                body.spawn((
                    Carried(id),
                    Mesh3d(kit.items[0].clone()),
                    MeshMaterial3d(kit.paint.clone()),
                    Transform::from_xyz(0.0, 0.2, -0.2).with_scale(Vec3::splat(0.24)),
                    Visibility::Hidden,
                ));
            });
    }
    let white = materials.add(StandardMaterial { unlit: true, ..default() });
    let part =
        |mesh| (Mesh3d(mesh), MeshMaterial3d(white.clone()), Visibility::Hidden, NotShadowCaster);
    commands.spawn((Ring, part(meshes.add(shapes::ring()))));
    let dot = meshes.add(shapes::dot());
    for i in 0..DOTS {
        commands.spawn((Dot(i), part(dot.clone())));
    }
}

/// 做事阶段的进度。
fn acting(f: f32) -> f32 {
    ((f - WALK) / (1.0 - WALK)).clamp(0.0, 1.0)
}

fn stand(
    time: Res<Time>,
    record: Res<Record>,
    clock: Res<Clock>,
    staging: Res<Staging>,
    mut people: Query<(&Person, &mut Transform)>,
) {
    let phase = clock.phase();
    let act = acting(phase.1);
    let events = &record.frames[phase.0 + 1].events;
    let turn = 1.0 - (-time.delta_secs() * 10.0).exp();
    for (person, mut transform) in &mut people {
        let pose = staging.pose(person.0, phase);
        // 干活时向前弯腰
        let busy = events.iter().any(|e| {
            matches!(e, Event::Gathered { agent, .. } | Event::Invested { agent, .. }
                | Event::HandMade { agent } if *agent == person.0)
        });
        let bow = if busy { (act * PI * 3.0).sin().abs() * 0.3 } else { 0.0 };
        let yaw = Quat::from_rotation_y(pose.toward.x.atan2(pose.toward.y));
        let goal = yaw * Quat::from_rotation_x(bow);
        transform.translation = land::on(pose.at.x, pose.at.y) + Vec3::Y * pose.hop;
        transform.rotation = transform.rotation.slerp(goal, turn);
    }
}

/// 背上画一件：有工具先画工具，否则画带得最多的一种。
fn carry(
    record: Res<Record>,
    clock: Res<Clock>,
    kit: Res<Kit>,
    mut items: Query<(&Carried, &mut Mesh3d, &mut Visibility)>,
    mut done: Local<Option<(usize, usize)>>,
) {
    let now = clock.shown();
    if *done == Some((record.run, now)) {
        return;
    }
    *done = Some((record.run, now));
    for (carried, mut mesh, mut visibility) in &mut items {
        let stock = record.frames[now].stock[carried.0];
        let most = (0..5).rev().max_by_key(|&g| stock[g]).unwrap_or(0);
        let good = if stock[4] > 0 { 4 } else { most };
        mesh.0 = kit.items[good].clone();
        *visibility = if stock[good] > 0 { Visibility::Inherited } else { Visibility::Hidden };
    }
}

/// 进入新的时段时，按这个时段的事件备好要飞的物品。
fn launch(
    mut commands: Commands,
    record: Res<Record>,
    clock: Res<Clock>,
    kit: Res<Kit>,
    old: Query<Entity, With<Flight>>,
    mut done: Local<Option<(usize, usize)>>,
) {
    let (k, _) = clock.phase();
    if *done == Some((record.run, k)) {
        return;
    }
    *done = Some((record.run, k));
    old.iter().for_each(|e| commands.entity(e).despawn());
    let frame = &record.frames[k + 1];
    let mut throw = |from, to, good: usize, count: u32, arc: f32| {
        let n = count.min(5);
        for i in 0..n {
            let late = i as f32 * 0.09;
            commands.spawn((
                Flight { from, to, during: (late, 0.6 + late), arc },
                Mesh3d(kit.items[good].clone()),
                MeshMaterial3d(kit.paint.clone()),
                Transform::from_scale(Vec3::splat(0.36)),
                Visibility::Hidden,
            ));
        }
    };
    let cell = |[x, y]: [u8; 2]| land::on(f32::from(x), f32::from(y));
    for e in &frame.events {
        match *e {
            Event::Traded { from, to, give, ask, .. } => {
                throw(End::Hands(from), End::Hands(to), give.0, give.1, 0.9);
                throw(End::Hands(to), End::Hands(from), ask.0, ask.1, 0.45);
            }
            Event::Gathered { agent, good, count } => {
                let me = Vec2::from(frame.people[agent].map(f32::from));
                let away = |s: &&crate::record::Site| {
                    me.distance_squared(Vec2::from(s.pos.map(f32::from)))
                };
                let near = record
                    .sites
                    .iter()
                    .filter(|s| s.good == good && s.alive(k))
                    .min_by(|a, b| away(a).total_cmp(&away(b)));
                if let Some(site) = near {
                    throw(End::Ground(cell(site.pos)), End::Hands(agent), good, count, 0.5);
                }
            }
            Event::Consumed { agent, good } => {
                throw(End::Hands(agent), End::Mouth(agent), good, 1, 0.0);
            }
            Event::Completed { pos, output, .. } => {
                let bench = cell(pos);
                throw(End::Ground(bench), End::Ground(bench + Vec3::Y * 0.6), 4, output, 0.6);
            }
            Event::Invested { .. }
            | Event::HandMade { .. }
            | Event::Joined { .. }
            | Event::Moved { .. } => {}
        }
    }
}

fn fly(
    clock: Res<Clock>,
    staging: Res<Staging>,
    mut flights: Query<(&Flight, &mut Transform, &mut Visibility)>,
) {
    let phase = clock.phase();
    let act = acting(phase.1);
    let place = |end: End| match end {
        End::Hands(id) => staging.head(id, phase) - Vec3::Y * 0.45,
        End::Mouth(id) => staging.head(id, phase) + Vec3::Y * 0.25,
        End::Ground(at) => at + Vec3::Y * 0.2,
    };
    for (flight, mut transform, mut visibility) in &mut flights {
        let (start, end) = flight.during;
        let p = (act - start) / (end - start);
        let flying = act > 0.0 && p > 0.0 && p < 1.0;
        *visibility = if flying { Visibility::Inherited } else { Visibility::Hidden };
        if flying {
            let lift = Vec3::Y * flight.arc * 4.0 * p * (1.0 - p);
            transform.translation = place(flight.from).lerp(place(flight.to), p) + lift;
            // 出手与到手时略小，像是被接住
            transform.scale = Vec3::splat(0.36 * (p.min(1.0 - p) * 6.0).min(1.0));
            transform.rotation = Quat::from_rotation_y(p * 3.0);
        }
    }
}

/// 选中的人脚下一圈，身后是走过的路。
#[allow(clippy::type_complexity)]
fn trail(
    clock: Res<Clock>,
    selected: Res<Selected>,
    staging: Res<Staging>,
    ring: Single<(&mut Transform, &mut Visibility), (With<Ring>, Without<Dot>)>,
    mut dots: Query<(&Dot, &mut Transform, &mut Visibility), Without<Ring>>,
) {
    let (mut at, mut show) = ring.into_inner();
    let mut points = Vec::new();
    if let Some(id) = selected.0 {
        let (k, _) = clock.phase();
        let here = staging.pose(id, clock.phase()).at;
        at.translation = land::on(here.x, here.y) + Vec3::Y * 0.05;
        *show = Visibility::Inherited;
        let mut route: Vec<_> =
            (k.saturating_sub(TRAIL)..=k).map(|k| staging.spots[k][id]).collect();
        route.push(here);
        for pair in route.windows(2) {
            let n = (pair[0].distance(pair[1]) * 4.0) as usize;
            points.extend((0..n).map(|s| pair[0].lerp(pair[1], s as f32 / n as f32)));
        }
        points.retain(|p| p.distance(here) > 0.35);
        // 放不下时保留最近的一段
        points.drain(..points.len().saturating_sub(DOTS));
    } else {
        *show = Visibility::Hidden;
    }
    for (dot, mut transform, mut visibility) in &mut dots {
        let Some(p) = points.get(dot.0) else {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        };
        transform.translation = land::on(p.x, p.y) + Vec3::Y * 0.06;
        visibility.set_if_neq(Visibility::Inherited);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::tests::sample;

    #[test]
    fn people_stay_in_their_cells_and_apart() {
        let r = sample();
        let s = Staging::new(&r);
        for (frame, spots) in r.frames.iter().zip(&s.spots) {
            for (cell, at) in frame.people.iter().zip(spots) {
                let off = (at - Vec2::from(cell.map(f32::from))).abs();
                assert!(off.max_element() <= 0.53, "{cell:?} {at}");
            }
            for (i, a) in spots.iter().enumerate() {
                assert!(spots[..i].iter().all(|b| a.distance(*b) > 0.1));
            }
        }
    }

    #[test]
    fn walks_join_up_between_periods() {
        let s = Staging::new(&sample());
        for id in 0..24 {
            for k in 0..239 {
                let (a, b) = (s.pose(id, (k, 1.0)).at, s.pose(id, (k + 1, 0.0)).at);
                assert!(a.distance(b) < 1e-4);
            }
        }
    }
}
