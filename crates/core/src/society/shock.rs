//! 从外部对世界动一次手。只供对照实验使用，规则本身从不触发。

use super::*;

/// 枯掉的麦田与新矿的范围。
const FIELD: u32 = 3;
const VEIN: usize = 4;
const GIFTS: usize = 12;
/// 食物需求低于此值算挨饿。
pub const HUNGRY: u32 = FULL / 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shock {
    /// 食物点最密的一片永久消失。
    Blight,
    /// 人最多处的 12 名居民各得一件工具。
    Tools,
    /// 人最多处的四个空格出现铁矿。
    Iron,
    /// 人最多处长出一片麦田，与最密的那片一样大。
    Sow,
    /// 同样大的麦田，长在挨饿的人最集中处。
    Relief,
}

impl Society {
    /// 返回受影响的格子。
    pub fn shock(&mut self, shock: Shock) -> Vec<Pos> {
        let size = self.params.size;
        let tiles = || (0..size).flat_map(|x| (0..size).map(move |y| [x, y]));
        let crowd =
            |p: &Pos| self.residents.iter().filter(|r| distance(r.pos, *p) <= REACH).count();
        let busiest = tiles().max_by_key(crowd).expect("地图不为空");
        let hit = |c: Pos, s: &Site| usize::from(s.good) == FOOD && distance(c, s.pos) <= FIELD;
        let dense = |c: &Pos| self.sites.iter().filter(|s| hit(*c, s)).count();
        let vacant = |center: Pos, count: usize| {
            let mut free: Vec<Pos> =
                tiles().filter(|p| self.sites.iter().all(|s| s.pos != *p)).collect();
            free.sort_by_key(|p| distance(*p, center));
            free.truncate(count);
            free
        };
        match shock {
            Shock::Blight => {
                let center = tiles().max_by_key(dense).expect("地图不为空");
                self.sites.extract_if(.., |s| hit(center, s)).map(|s| s.pos).collect()
            }
            Shock::Tools => {
                let mut near: Vec<usize> = (0..self.residents.len()).collect();
                near.retain(|&i| self.residents[i].free() > 0);
                near.sort_by_key(|&i| distance(self.residents[i].pos, busiest));
                near.truncate(GIFTS);
                for i in near {
                    self.endow(i, [0, 0, 0, 0, 1]);
                }
                vec![busiest]
            }
            Shock::Iron => {
                let free = vacant(busiest, VEIN);
                self.open(IRON, &free);
                free
            }
            Shock::Sow | Shock::Relief => {
                let hungry = |p: &Pos| {
                    let near = |r: &&Resident| distance(r.pos, *p) <= FIELD;
                    let people = self.residents.iter().filter(near);
                    (people.filter(|r| r.needs[FOOD] < HUNGRY).count(), crowd(p))
                };
                let center = match shock {
                    Shock::Relief => tiles().max_by_key(hungry).expect("地图不为空"),
                    _ => busiest,
                };
                let free = vacant(center, tiles().map(|c| dense(&c)).max().unwrap_or(0));
                self.open(FOOD, &free);
                free
            }
        }
    }

    /// 在空格上开出存量充足的资源点；用于新增，也用于把枯掉的麦田原地种回来。
    pub fn open(&mut self, good: usize, tiles: &[Pos]) {
        for &pos in tiles {
            debug_assert!(self.sites.iter().all(|s| s.pos != pos));
            self.sites.push(Site { pos, good: good as u8, stock: SITE_MAX });
        }
    }
}
