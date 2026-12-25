//! 低多边形造型。所有零件合进一个带顶点色的网格，全场共用一种材质。

use bevy::asset::RenderAssetUsages;
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub fn hex(v: u32) -> LinearRgba {
    let [_, r, g, b] = v.to_be_bytes();
    Srgba::rgb_u8(r, g, b).into()
}

pub fn mix(a: LinearRgba, b: LinearRgba, t: f32) -> LinearRgba {
    a.mix(&b, t.clamp(0.0, 1.0))
}

const FOOD: u32 = 0xffc53a;
const WOOD: u32 = 0x96603c;
const CUT: u32 = 0xe3bd86;
const STONE: u32 = 0xc9ccd2;
const STONE_DARK: u32 = 0xadb3bf;
const IRON: u32 = 0x56668c;
const TRUNK: u32 = 0x6f4a34;

#[derive(Default)]
pub struct Shape {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    colors: Vec<[f32; 4]>,
}

impl Shape {
    pub fn triangle(&mut self, v: [Vec3; 3], color: LinearRgba) {
        let normal = (v[1] - v[0]).cross(v[2] - v[0]).normalize_or_zero();
        if normal == Vec3::ZERO {
            return;
        }
        self.positions.extend(v);
        self.normals.extend([normal; 3]);
        self.colors.extend([color.to_f32_array(); 3]);
    }

    pub fn add(&mut self, part: impl Into<Mesh>, at: Transform, color: u32) -> &mut Self {
        let part: Mesh = part.into();
        for t in part.triangles().expect("内置图元都是三角形网格") {
            self.triangle(t.vertices.map(|v| at.transform_point(v)), hex(color));
        }
        self
    }

    pub fn mesh(self) -> Mesh {
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors)
    }
}

fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_xyz(x, y, z)
}

/// 竖直的棱台；上端半径为 0 即为锥。
fn post(top: f32, bottom: f32, height: f32, sides: u32) -> Mesh {
    ConicalFrustum { radius_top: top, radius_bottom: bottom, height }
        .mesh()
        .resolution(sides)
        .into()
}

fn block(x: f32, y: f32, z: f32) -> Mesh {
    Cuboid::new(x, y, z).into()
}

fn ball(r: f32) -> Mesh {
    Sphere::new(r).mesh().ico(1).expect("细分级数很小")
}

fn gem(r: f32) -> Mesh {
    Sphere::new(r).mesh().ico(0).expect("细分级数很小")
}

/// 五种物品，高约 1，立在原点。
pub fn item(good: usize) -> Mesh {
    let mut s = Shape::default();
    match good {
        0 => {
            for i in 0..5 {
                let (sin, cos) = (i as f32 / 5.0 * TAU).sin_cos();
                let lean = Quat::from_rotation_z(-cos * 0.35) * Quat::from_rotation_x(sin * 0.35);
                let stalk = at(cos * 0.13, 0.5, sin * 0.13).with_rotation(lean);
                s.add(post(0.04, 0.04, 0.75, 6), stalk, FOOD);
                let ear = at(cos * 0.27, 0.93, sin * 0.27).with_scale(vec3(1.0, 1.8, 1.0));
                s.add(gem(0.1), ear, FOOD);
            }
            s.add(post(0.18, 0.18, 0.12, 8), at(0.0, 0.42, 0.0), 0xc4562f);
        }
        1 => {
            let lying = Quat::from_rotation_x(FRAC_PI_2);
            for (x, y) in [(-0.2, 0.17), (0.2, 0.17), (0.0, 0.5)] {
                s.add(post(0.18, 0.18, 1.05, 8), at(x, y, 0.0).with_rotation(lying), WOOD);
                s.add(post(0.13, 0.13, 1.09, 8), at(x, y, 0.0).with_rotation(lying), CUT);
            }
        }
        2 => {
            let turn = Quat::from_rotation_y;
            s.add(block(0.85, 0.6, 0.65), at(0.0, 0.3, 0.0).with_rotation(turn(0.25)), STONE);
            s.add(
                block(0.5, 0.32, 0.45),
                at(0.05, 0.75, 0.0).with_rotation(turn(-0.3)),
                STONE_DARK,
            );
        }
        3 => {
            let lying = Quat::from_rotation_x(FRAC_PI_2);
            for (x, y) in [(-0.27, 0.17), (0.27, 0.17), (0.0, 0.49)] {
                s.add(post(0.2, 0.28, 1.0, 4), at(x, y, 0.0).with_rotation(lying), IRON);
            }
        }
        _ => {
            let lean = Quat::from_rotation_z(-0.28);
            let on = |y: f32| Transform::from_rotation(lean) * at(0.0, y, 0.0);
            s.add(post(0.07, 0.07, 1.15, 6), on(0.55), CUT);
            s.add(block(0.82, 0.3, 0.3), on(1.02), 0xe2523d);
        }
    }
    s.mesh()
}

/// 居民，面朝 +z。衣着只为区分，不代表身份。
pub fn person(id: usize) -> Mesh {
    const CLOTH: [u32; 6] = [0x3d6fb4, 0xd9534a, 0xf5f0e4, 0x7a5ca8, 0x2f8f8a, 0xe58fa0];
    const SKIN: [u32; 3] = [0xf3cda6, 0xc98f66, 0x8d5a3f];
    const HAT: [u32; 3] = [0xf6ead0, 0x7a4b3a, 0xdfc27b];
    let mut s = Shape::default();
    s.add(post(0.075, 0.17, 0.36, 8), at(0.0, 0.2, 0.0), CLOTH[id % 6]);
    s.add(ball(0.105), at(0.0, 0.46, 0.0), SKIN[id % 3]);
    s.add(post(0.0, 0.15, 0.13, 8), at(0.0, 0.59, 0.0), HAT[id * 7 % 3]);
    s.mesh()
}

pub fn wheat() -> Mesh {
    let mut s = Shape::default();
    for b in 0..7 {
        let tall = 0.34 + (b * 3 % 7) as f32 * 0.012;
        s.add(block(0.055, tall, 0.055), at(0.0, tall / 2.0, (b as f32 - 3.0) * 0.123), FOOD);
    }
    s.mesh()
}

pub fn stubble() -> Mesh {
    let mut s = Shape::default();
    for b in 0..7 {
        s.add(block(0.05, 0.08, 0.05), at(0.0, 0.03, (b as f32 - 3.0) * 0.123), 0xd3b571);
    }
    s.mesh()
}

/// 枯死的麦子：灰褐、东倒西歪。
pub fn withered() -> Mesh {
    let mut s = Shape::default();
    for b in 0..7 {
        let tall = 0.15 + (b * 5 % 7) as f32 * 0.012;
        let lean = Quat::from_rotation_x((b * 3 % 7) as f32 * 0.22 - 0.66);
        let foot = at(0.0, 0.0, (b as f32 - 3.0) * 0.123).with_rotation(lean);
        s.add(block(0.045, tall, 0.045), foot * at(0.0, tall / 2.0, 0.0), 0x8a7a66);
    }
    s.mesh()
}

pub fn tree(variant: usize) -> Mesh {
    let leaf = [0x33795f, 0x3f8c66, 0x2a6a5c][variant % 3];
    let mut s = Shape::default();
    s.add(post(0.035, 0.035, 0.24, 6), at(0.0, 0.1, 0.0), TRUNK);
    s.add(post(0.0, 0.21, 0.55, 7), at(0.0, 0.42, 0.0), leaf);
    let upper = at(0.0, 0.7, 0.0).with_rotation(Quat::from_rotation_y(0.5));
    s.add(post(0.0, 0.145, 0.42, 7), upper, leaf);
    s.mesh()
}

pub fn stump() -> Mesh {
    let mut s = Shape::default();
    s.add(post(0.045, 0.05, 0.08, 7), at(0.0, 0.03, 0.0), CUT);
    s.mesh()
}

/// 石头或铁矿的一块；铁矿两种颜色混在一起。
pub fn rock(good: usize, variant: usize) -> Mesh {
    let colors = if good == 2 { [STONE, STONE_DARK] } else { [IRON, 0x7d5470] };
    let mut s = Shape::default();
    let turn = Quat::from_euler(EulerRot::XYZ, 0.4, variant as f32, 0.2);
    let body = at(0.0, 0.2, 0.0).with_rotation(turn).with_scale(vec3(1.0, 1.1, 0.95));
    s.add(gem(0.5), body, colors[variant % 2]);
    s.mesh()
}

pub fn rubble() -> Mesh {
    let mut s = Shape::default();
    s.add(gem(0.06), at(0.0, 0.02, 0.0).with_scale(vec3(1.0, 0.6, 1.0)), 0xb6ac93);
    s.mesh()
}

pub fn tuft(east: bool) -> Mesh {
    let mut s = Shape::default();
    s.add(post(0.0, 0.035, 0.12, 5), at(0.0, 0.05, 0.0), if east { 0x558f58 } else { 0x94b152 });
    s.mesh()
}

pub fn lamp_post() -> Mesh {
    let mut s = Shape::default();
    s.add(post(0.022, 0.022, 0.62, 6), at(0.0, 0.31, 0.0), 0x5a4636);
    s.mesh()
}

pub fn lamp_bulb() -> Mesh {
    gem(0.5)
}

/// 共同库存的棚子。
pub fn tent() -> Mesh {
    let mut s = Shape::default();
    for (x, z) in [(-0.42, -0.36), (0.42, -0.36), (-0.42, 0.36), (0.42, 0.36)] {
        s.add(post(0.03, 0.03, 0.8, 6), at(x, 0.38, z), TRUNK);
    }
    let roof = at(0.0, 0.93, 0.0).with_rotation(Quat::from_rotation_y(PI / 4.0));
    s.add(post(0.06, 0.78, 0.34, 4), roof, 0xe9715a);
    s.mesh()
}

/// 投料台。记录里只有件数，因此料块不区分种类。
pub fn bench(inputs: usize) -> Mesh {
    let mut s = Shape::default();
    s.add(block(0.5, 0.05, 0.28), at(0.0, 0.17, 0.0), CUT);
    for x in [-0.2, 0.2] {
        s.add(block(0.05, 0.16, 0.22), at(x, 0.08, 0.0), TRUNK);
    }
    for i in 0..inputs.min(3) {
        s.add(block(0.1, 0.1, 0.18), at(-0.14 + i as f32 * 0.14, 0.24, 0.0), 0xa99a86);
    }
    s.mesh()
}

pub fn ring() -> Mesh {
    Torus { minor_radius: 0.022, major_radius: 0.27 }.into()
}

pub fn dot() -> Mesh {
    let mut s = Shape::default();
    s.add(Circle::new(0.05), Transform::from_rotation(Quat::from_rotation_x(-PI / 2.0)), 0xffffff);
    s.mesh()
}
