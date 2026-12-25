//! 时间、镜头与天色。

use crate::Args;
use crate::island::Glow;
use crate::live::Live;
use crate::people::Staging;
use crate::record::Record;
use crate::shapes::{hex, mix};
use bevy::camera::{Exposure, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, GlobalAmbientLight};
use bevy::prelude::*;
use std::f32::consts::{PI, TAU};

/// 1 倍速下一个时段的秒数
const STEP: f32 = 2.0;
/// 每个时段先走路，再做事；这是走路所占的部分
pub const WALK: f32 = 0.55;
pub const SPEEDS: [f32; 4] = [1.0, 2.0, 4.0, 8.0];

#[derive(Resource)]
pub struct Clock {
    pub t: f32,
    pub playing: bool,
    pub speed: usize,
    pub last: usize,
    /// 世界还在往下走，没有终点
    pub live: bool,
}

impl Clock {
    pub fn set(&mut self, t: f32) {
        self.t = t.clamp(0.0, self.last as f32);
    }

    /// 正在进行的时段及其进度。
    pub fn phase(&self) -> (usize, f32) {
        let i = (self.t as usize).min(self.last - 1);
        (i, self.t - i as f32)
    }

    /// 画面上的存货、棚子等应当对应哪一帧：做事阶段过半即生效。
    pub fn shown(&self) -> usize {
        let (i, f) = self.phase();
        i + usize::from(f >= WALK + (1.0 - WALK) * 0.5)
    }

    pub fn ended(&self) -> bool {
        self.t >= self.last as f32
    }

    /// 正在回看过去。
    pub fn behind(&self) -> bool {
        self.live && self.last as f32 - self.t > 1.5
    }

    /// 回到最新的一刻。
    pub fn now(&mut self) {
        self.t = self.last as f32;
    }

    pub fn toggle(&mut self) {
        if self.ended() && !self.live {
            self.t = 0.0;
            self.playing = true;
        } else {
            self.playing = !self.playing;
        }
    }
}

#[derive(Resource, Default)]
pub struct Selected(pub Option<usize>);

/// 三档镜头，依次为画面竖直方向能看到多少格。
const ZOOM: [f32; 3] = [19.6, 11.0, 7.0];
/// 右侧开着面板时，全岛缩进剩下的地方。
const BESIDE: f32 = 24.5;
const HOME: Vec2 = Vec2::new(7.9, 8.1);

#[derive(Resource)]
pub struct Rig {
    pub level: usize,
    target: Vec2,
    now: (Vec2, f32),
    /// 右侧面板遮住的宽度占画面高度的比例
    pub covered: f32,
}

impl Rig {
    pub fn zoom(&mut self, step: i32) {
        let level = self.level as i32 + step;
        self.level = level.clamp(0, ZOOM.len() as i32 - 1) as usize;
    }

    /// 按画面高度的比例平移。
    pub fn pan(&mut self, by: Vec2) {
        let (right, down) = screen_axes();
        self.target -= (right * by.x + down * by.y) * self.now.1;
        self.target = self.target.clamp(Vec2::ZERO, Vec2::splat(15.0));
    }

    pub fn home(&mut self) {
        self.level = 0;
        self.target = HOME;
    }

    /// 拉近后地面会铺到底部，控件需要底色。
    pub fn closeness(&self) -> f32 {
        ((ZOOM[0] - self.now.1) / 5.0).clamp(0.0, 1.0)
    }
}

const PITCH: f32 = 33.0 * PI / 180.0;

/// 画面上向右、向下一个单位分别对应地面上多远。
pub fn screen_axes() -> (Vec2, Vec2) {
    let s = std::f32::consts::FRAC_1_SQRT_2;
    (vec2(s, -s), vec2(s, s) / PITCH.sin())
}

/// 1 为白天，0 为黑夜。装饰，不影响记录。
#[derive(Resource)]
pub struct Daylight(pub f32);

fn daylight(t: f32) -> f32 {
    let wave = 0.5 + 0.5 * ((t - 20.0) / 120.0 * TAU).cos();
    let x = ((wave - 0.2) / 0.5).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[derive(Component)]
struct Sun;
#[derive(Component)]
struct Sky;

/// 随天色变化的几种材质。
#[derive(Resource)]
pub struct Tints {
    pub sea: Handle<StandardMaterial>,
    pub shoal: Handle<StandardMaterial>,
    pub glow: Handle<StandardMaterial>,
}

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TimeSet;

pub struct ViewPlugin;

impl Plugin for ViewPlugin {
    fn build(&self, app: &mut App) {
        let last = app.world().resource::<Record>().last();
        let live = app.world().contains_resource::<Live>();
        let shot = app.world().resource::<Args>().shot.clone();
        let famine = app.world().resource::<Record>().famine.is_some();
        let speed = usize::from(live) + usize::from(famine);
        let mut clock = Clock { t: 0.0, playing: shot.path.is_none(), speed, last, live };
        clock.set(shot.at.unwrap_or(if live { last as f32 } else { 0.0 }));
        let level = shot.level.min(2);
        app.insert_resource(clock)
            .insert_resource(Selected(shot.agent))
            .insert_resource(Rig { level, target: HOME, now: (HOME, ZOOM[level]), covered: 0.0 })
            .insert_resource(Daylight(1.0))
            .insert_resource(DirectionalLightShadowMap { size: 4096 })
            .insert_resource(ClearColor(Color::BLACK))
            .add_systems(Startup, setup)
            .add_systems(Update, advance.in_set(TimeSet))
            .add_systems(Update, (follow, tint).after(TimeSet));
    }
}

fn setup(mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        // 颜色直接按配色表输出：不做色调映射，曝光取 1
        Tonemapping::None,
        DebandDither::Disabled,
        Exposure { ev100: -(1.2f32.log2()) },
        Projection::Orthographic(OrthographicProjection {
            near: 0.1,
            far: 90.0,
            scaling_mode: ScalingMode::FixedVertical { viewport_height: ZOOM[0] },
            ..OrthographicProjection::default_3d()
        }),
        Transform::default(),
    ));
    commands.spawn((
        Sun,
        DirectionalLight { shadow_maps_enabled: true, ..default() },
        CascadeShadowConfigBuilder {
            num_cascades: 1,
            minimum_distance: 0.1,
            maximum_distance: 80.0,
            ..default()
        }
        .build(),
        Transform::from_xyz(-13.0, 15.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // 与环境光一起近似天空与地面两色的半球光
    commands.spawn((
        Sky,
        DirectionalLight { shadow_maps_enabled: false, ..default() },
        Transform::from_xyz(0.0, 1.0, 0.0).looking_at(Vec3::ZERO, Vec3::Z),
    ));
}

fn advance(
    time: Res<Time>,
    mut clock: ResMut<Clock>,
    mut record: ResMut<Record>,
    mut staging: ResMut<Staging>,
    mut selected: ResMut<Selected>,
    mut rig: ResMut<Rig>,
    mut live: Option<ResMut<Live>>,
) {
    if let Some(live) = &mut live
        && let Some(chapter) = live.next.take()
    {
        if let Err(e) = live.restart(chapter, &mut record) {
            error!("{e}");
            return;
        }
        *staging = Staging::new(&record);
        selected.0 = None;
        rig.home();
        clock.last = record.last();
        clock.now();
        clock.playing = true;
        // 荒年一局约三分钟
        clock.speed = if record.famine.is_some() { 2 } else { 1 };
        return;
    }
    if !clock.playing {
        return;
    }
    let t = clock.t + time.delta_secs() * SPEEDS[clock.speed] / STEP;
    if let Some(live) = &mut live {
        // 只比画面多算一个时段，动手才能立刻生效
        if let Err(e) = live.reach(t as usize + 1, &mut record) {
            error!("{e}");
            clock.playing = false;
            return;
        }
        staging.extend(&record);
        clock.last = record.last();
    }
    clock.set(t);
    clock.playing = !clock.ended();
}

fn follow(
    time: Res<Time>,
    clock: Res<Clock>,
    selected: Res<Selected>,
    staging: Res<Staging>,
    mut rig: ResMut<Rig>,
    camera: Single<(&mut Transform, &mut Projection), With<Camera3d>>,
) {
    let mut zoom = ZOOM[rig.level];
    if let Some(id) = selected.0 {
        // 看全岛时不拉近，这个人找吃的的地方才都在画面里
        if rig.level == 0 {
            rig.target = HOME;
            zoom = BESIDE;
        } else {
            rig.target = staging.pose(id, clock.phase()).at;
        }
    }
    let goal = rig.target + screen_axes().0 * rig.covered * zoom / 2.0;
    let k = 1.0 - (-time.delta_secs() * 5.0).exp();
    rig.now = (rig.now.0.lerp(goal, k), rig.now.1.lerp(zoom, k));

    let (mut transform, mut projection) = camera.into_inner();
    let look = vec3(rig.now.0.x, 0.6, rig.now.0.y);
    let back = Quat::from_rotation_y(PI / 4.0) * Quat::from_rotation_x(-PITCH) * Vec3::Z;
    *transform = Transform::from_translation(look + back * 45.0).looking_at(look, Vec3::Y);
    if let Projection::Orthographic(lens) = &mut *projection {
        lens.scaling_mode = ScalingMode::FixedVertical { viewport_height: rig.now.1 };
    }
}

#[allow(clippy::too_many_arguments)]
fn tint(
    clock: Res<Clock>,
    tints: Res<Tints>,
    mut light: ResMut<Daylight>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut sun: Single<&mut DirectionalLight, (With<Sun>, Without<Sky>)>,
    mut sky: Single<&mut DirectionalLight, (With<Sky>, Without<Sun>)>,
    mut glows: Query<(&Glow, &mut PointLight)>,
) {
    let day = daylight(clock.t);
    light.0 = day;
    let blend = |night: u32, noon: u32| mix(hex(night), hex(noon), day);
    let mut paint = |handle: &Handle<StandardMaterial>, color: LinearRgba| {
        if let Some(mut m) = materials.get_mut(handle) {
            m.base_color = color.into();
        }
    };
    paint(&tints.sea, blend(0x18264a, 0x6fb7b6));
    paint(&tints.shoal, blend(0x22376a, 0x93cfc6));
    paint(&tints.glow, blend(0xffd88a, 0xf0cf8c));

    // 天亮与天黑之间带一点暖色
    let dusk = 4.0 * day * (1.0 - day);
    sun.color = mix(blend(0x9db4ff, 0xfff0d2), hex(0xffa468), dusk * 0.6).into();
    sun.illuminance = 0.75f32.lerp(2.7, day);
    // 半球光 = 两色平均 + 朝上的面额外得到的差值
    let above = blend(0x5c78c4, 0xeaf6ff);
    let below = blend(0x1b2142, 0xb99f78);
    let strength = 0.95f32.lerp(1.55, day);
    ambient.color = mix(above, below, 0.5).into();
    ambient.brightness = strength / PI;
    let extra = (above + below * -1.0) * 0.5;
    sky.color = LinearRgba::rgb(extra.red, extra.green, extra.blue).into();
    sky.illuminance = strength;
    for (glow, mut point) in &mut glows {
        point.intensity = glow.0 * (1.0 - day) * 1.1 * 4.0 * PI;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_take_effect_only_after_the_walk() {
        let mut c = Clock { t: 0.0, playing: true, speed: 0, last: 10, live: false };
        let mut shown = |t: f32| {
            c.set(t);
            c.shown()
        };
        assert_eq!([shown(3.0), shown(3.5), shown(3.9), shown(4.0)], [3, 3, 4, 4]);
        assert_eq!([shown(10.0), shown(99.0), shown(-1.0)], [10, 10, 0]);
    }

    #[test]
    fn it_starts_in_daylight_and_gets_dark() {
        assert!(daylight(0.0) > 0.9 && daylight(117.0) > 0.6 && daylight(205.0) < 0.05);
    }
}
