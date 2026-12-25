//! 从外部对世界动一次手，由对照实验或玩家发起；规则本身从不触发。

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
        let busiest = self.busiest();
        match shock {
            Shock::Blight => {
                let dense = |c: &Pos| self.field(*c).len();
                let gone = self.field(self.tiles().max_by_key(dense).expect("地图不为空"));
                self.close(&gone);
                gone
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
                let free = self.vacant(busiest, VEIN);
                self.open(IRON, &free);
                free
            }
            Shock::Sow | Shock::Relief => {
                let center = if shock == Shock::Relief { self.hungriest() } else { busiest };
                let free = self.vacant(center, self.largest_field());
                self.open(FOOD, &free);
                free
            }
        }
    }

    fn tiles(&self) -> impl Iterator<Item = Pos> + use<> {
        let size = self.params.size;
        (0..size).flat_map(move |x| (0..size).map(move |y| [x, y]))
    }

    fn crowd(&self, p: Pos) -> usize {
        self.residents.iter().filter(|r| distance(r.pos, p) <= REACH).count()
    }

    /// 身边人最多的一格。
    pub fn busiest(&self) -> Pos {
        self.tiles().max_by_key(|p| self.crowd(*p)).expect("地图不为空")
    }

    /// 身边挨饿的人最多的一格。
    pub fn hungriest(&self) -> Pos {
        let hungry = |p: &Pos| {
            let near = self.residents.iter().filter(|r| distance(r.pos, *p) <= FIELD);
            (near.filter(|r| r.needs[FOOD] < HUNGRY).count(), self.crowd(*p))
        };
        self.tiles().max_by_key(hungry).expect("地图不为空")
    }

    /// 种在哪里，能让所有人离最近的麦田最近。
    pub fn neediest(&self) -> Pos {
        let fields: Vec<Pos> =
            self.sites.iter().filter(|s| usize::from(s.good) == FOOD).map(|s| s.pos).collect();
        let far = |r: &Resident| fields.iter().map(|f| distance(r.pos, *f)).min();
        let now: Vec<u32> = self.residents.iter().map(|r| far(r).unwrap_or(u32::MAX)).collect();
        let total = |p: &Pos| -> u64 {
            let people = self.residents.iter().zip(&now);
            people.map(|(r, &d)| u64::from(d.min(distance(r.pos, *p)))).sum()
        };
        self.tiles().min_by_key(total).expect("地图不为空")
    }

    /// 枯掉 `gone`、种下 `new` 之后，每个人离最近的麦田有多远。
    fn walks(&self, gone: &[Pos], new: &[Pos]) -> Vec<u32> {
        let old = self.sites.iter().filter(|s| usize::from(s.good) == FOOD).map(|s| s.pos);
        let fields: Vec<Pos> =
            old.filter(|p| !gone.contains(p)).chain(new.iter().copied()).collect();
        // 一片麦田也没有时，按横穿地图算
        let none = 2 * u32::from(self.params.size);
        let near = |r: &Resident| fields.iter().map(|f| distance(r.pos, *f)).min().unwrap_or(none);
        self.residents.iter().map(near).collect()
    }

    /// 同上，所有人的距离之和。
    pub fn strain(&self, gone: &[Pos], new: &[Pos]) -> u32 {
        self.walks(gone, new).iter().sum()
    }

    /// 枯掉 `gone` 之后，有几个人要走更远才到麦田。
    pub fn dependents(&self, gone: &[Pos]) -> usize {
        let (now, then) = (self.walks(&[], &[]), self.walks(gone, &[]));
        now.iter().zip(&then).filter(|(a, b)| b > a).count()
    }

    /// `center` 一带的麦田。
    pub fn field(&self, center: Pos) -> Vec<Pos> {
        let near = |s: &&Site| usize::from(s.good) == FOOD && distance(center, s.pos) <= FIELD;
        self.sites.iter().filter(near).map(|s| s.pos).collect()
    }

    /// 最密的一片麦田有几格。
    pub fn largest_field(&self) -> usize {
        self.tiles().map(|c| self.field(c).len()).max().unwrap_or(0)
    }

    /// 离 `center` 最近的若干没有资源的格子。
    pub fn vacant(&self, center: Pos, count: usize) -> Vec<Pos> {
        let mut free: Vec<Pos> =
            self.tiles().filter(|p| self.sites.iter().all(|s| s.pos != *p)).collect();
        free.sort_by_key(|p| distance(*p, center));
        free.truncate(count);
        free
    }

    /// 资源点连同存量永久消失。
    pub fn close(&mut self, tiles: &[Pos]) {
        self.sites.retain(|s| !tiles.contains(&s.pos));
    }

    /// 在空格上开出存量充足的资源点；用于新增，也用于把枯掉的麦田原地种回来。
    pub fn open(&mut self, good: usize, tiles: &[Pos]) {
        for &pos in tiles {
            debug_assert!(self.sites.iter().all(|s| s.pos != pos));
            self.sites.push(Site { pos, good: good as u8, stock: SITE_MAX });
        }
    }
}
