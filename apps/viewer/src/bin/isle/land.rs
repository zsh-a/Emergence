//! 岛的形状与颜色。起伏和海岸线是装饰；小路的深浅来自走过的人数。

use crate::record::Record;
use crate::shapes::{Shape, hex, mix};
use bevy::prelude::*;

const CENTER: f32 = 7.5;
const HALF: f32 = 11.5;
const CELLS: usize = 112;
/// 足迹按半格统计
const GRID: usize = 33;
/// 小路只看最近这么多时段
const WINDOW: usize = 60;

pub fn hash(x: f32, y: f32) -> f32 {
    let s = (f64::from(x) * 127.1 + f64::from(y) * 311.7).sin() * 43758.5453;
    (s - s.floor()) as f32
}

fn noise(x: f32, y: f32) -> f32 {
    let (i, j) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (ease(x - i), ease(y - j));
    let row = |j: f32| hash(i, j).lerp(hash(i + 1.0, j), u);
    row(j).lerp(row(j + 1.0), v)
}

/// 离海岸的远近：岸线为 0，岛内为正。
pub fn edge(x: f32, y: f32) -> f32 {
    let (dx, dy) = ((x - CENTER) / 10.1, (y - CENTER) / 10.1);
    let r = (dx.powi(4) + dy.powi(4)).powf(0.25);
    1.0 - r + (noise(x * 0.33 + 9.0, y * 0.33) - 0.5) * 0.16
}

pub fn height(x: f32, y: f32) -> f32 {
    let e = edge(x, y);
    if e < 0.0 {
        return (e * 14.0).max(-1.1);
    }
    let hill = ((noise(x * 0.21 + 3.0, y * 0.21 + 7.0) - 0.35) * 2.0).max(0.0);
    0.16 + (e * 5.0).min(1.0) * 0.55 + hill * (e * 4.0).min(1.0)
}

/// 地面上的一点。
pub fn on(x: f32, y: f32) -> Vec3 {
    vec3(x, height(x, y), y)
}

/// 最近一段时间的足迹，越近越重。
pub struct Footprints {
    grid: Vec<f32>,
    full: f32,
}

impl Footprints {
    pub fn new(record: &Record, upto: usize) -> Self {
        let mut grid = vec![0.0; GRID * GRID];
        for k in upto.saturating_sub(WINDOW - 1).max(1)..=upto {
            let weight = 1.0 - (upto - k) as f32 / WINDOW as f32;
            for (a, b) in record.frames[k - 1].people.iter().zip(&record.frames[k].people) {
                if a == b {
                    continue;
                }
                let (a, b) = (a.map(f32::from), b.map(f32::from));
                let n = ((b[0] - a[0]).hypot(b[1] - a[1]) * 2.0) as usize;
                for s in 0..=n {
                    let t = s as f32 / n as f32;
                    let at = |i: usize| (a[i].lerp(b[i], t) * 2.0) as usize;
                    grid[at(1) * GRID + at(0)] += weight / n as f32;
                }
            }
        }
        let mut sorted = grid.clone();
        sorted.sort_by(|a, b| b.total_cmp(a));
        // 最热的几十处算“走成了路”；开头人迹少时不夸大
        let full = sorted[45].max(2.0);
        Self { grid, full }
    }

    pub fn at(&self, x: f32, y: f32) -> f32 {
        let top = (GRID - 2) as f32;
        let (x, y) = ((x * 2.0).clamp(0.0, top), (y * 2.0).clamp(0.0, top));
        let (i, j) = (x as usize, y as usize);
        let get = |i: usize, j: usize| self.grid[j * GRID + i];
        let row = |j: usize| get(i, j).lerp(get(i + 1, j), x.fract());
        (row(j).lerp(row(j + 1), y.fract()) / self.full).min(1.0)
    }
}

struct Face {
    at: Vec2,
    base: LinearRgba,
    walkable: bool,
}

/// 地形网格：形状不变，颜色随足迹更新。
#[derive(Resource)]
pub struct Land {
    faces: Vec<Face>,
    pub mesh: Handle<Mesh>,
}

impl Land {
    pub fn new(meshes: &mut Assets<Mesh>) -> Self {
        let point = |i: usize, j: usize| {
            let along = |i: usize| CENTER + (i as f32 / CELLS as f32 * 2.0 - 1.0) * HALF;
            let shake = |a: f32, b: f32| (hash(a, b) - 0.5) * 0.12;
            let (x, y) = (along(i), along(j));
            on(x + shake(i as f32, j as f32), y + shake(j as f32, i as f32 + 50.0))
        };
        let mut shape = Shape::default();
        let mut faces = Vec::new();
        for i in 0..CELLS {
            for j in 0..CELLS {
                let q = [point(i, j), point(i, j + 1), point(i + 1, j + 1), point(i + 1, j)];
                let split =
                    if (i + j) % 2 == 1 { [[0, 1, 2], [0, 2, 3]] } else { [[0, 1, 3], [1, 2, 3]] };
                for corner in split {
                    let v = corner.map(|k| q[k]);
                    let mid = (v[0] + v[1] + v[2]) / 3.0;
                    if mid.y < -0.6 {
                        continue;
                    }
                    shape.triangle(v, LinearRgba::WHITE);
                    faces.push(Self::face(mid));
                }
            }
        }
        Self { faces, mesh: meshes.add(shape.mesh()) }
    }

    fn face(mid: Vec3) -> Face {
        let at = vec2(mid.x, mid.z);
        if edge(at.x, at.y) < 0.035 {
            return Face { at, base: hex(0xefe0b4), walkable: false };
        }
        let across = (at.x - 4.0 + (noise(at.x * 0.6, at.y * 0.6) - 0.5) * 5.0) / 8.0;
        let ground = mix(hex(0xc3cc7c), hex(0x6b9f74), across);
        let ground = mix(ground, hex(0xd8d59a), (mid.y - 0.95) * 0.9);
        let base = ground * (1.0 + (noise(at.x * 1.7, at.y * 1.7) - 0.5) * 0.14);
        Face { at, base, walkable: true }
    }

    pub fn repaint(&self, meshes: &mut Assets<Mesh>, prints: &Footprints) {
        let path = hex(0xf3e2b8);
        let mut colors = Vec::with_capacity(self.faces.len() * 3);
        for f in &self.faces {
            let worn = if f.walkable { prints.at(f.at.x, f.at.y).powf(0.7) * 1.1 } else { 0.0 };
            colors.extend([mix(f.base, path, worn).to_f32_array(); 3]);
        }
        if let Some(mut mesh) = meshes.get_mut(&self.mesh) {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
        }
    }
}

/// 岸边一圈浅水，外缘随噪声进退。
pub fn shoal() -> Shape {
    const N: usize = 360;
    let reach = |i: usize| {
        let a = (i % N) as f32 / N as f32 * std::f32::consts::TAU;
        let at = |r: f32| (CENTER + a.cos() * r, CENTER + a.sin() * r);
        let find = |level: f32| {
            let mut r = 6.0;
            while r < 16.0 && {
                let (x, y) = at(r);
                edge(x, y) + (noise(x * 0.9, y * 0.9) - 0.5) * 0.03 > level
            } {
                r += 0.02;
            }
            let (x, y) = at(r);
            // 以岛心为原点，方便整体轻微缩放
            vec3(x - CENTER, 0.0, y - CENTER)
        };
        (find(0.05), find(-0.12))
    };
    let mut shape = Shape::default();
    for i in 0..N {
        let ((a, b), (c, d)) = (reach(i), reach(i + 1));
        shape.triangle([a, c, b], LinearRgba::WHITE);
        shape.triangle([b, c, d], LinearRgba::WHITE);
    }
    shape
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cell_is_on_dry_land() {
        for x in 0..16u8 {
            for y in 0..16u8 {
                assert!(height(f32::from(x), f32::from(y)) > 0.1, "{x},{y}");
            }
        }
    }

    #[test]
    fn paths_only_use_the_past() {
        let r = crate::record::tests::sample();
        assert!(Footprints::new(&r, 0).grid.iter().all(|&v| v == 0.0));
        assert!(Footprints::new(&r, 240).grid.iter().any(|&v| v > 2.0));
    }
}
