//! 读取并校验记录。通过校验后，其余模块可以放心按下标取值。

use bevy::prelude::Resource;
use serde_json::Value;
use std::ops::Range;
use std::path::Path;

pub const GOODS: [&str; 5] = ["食物", "木材", "石材", "铁", "工具"];
pub const SITE_CAP: usize = 6;

/// 随程序打包的记录，单个文件即可运行。
pub const BUILT_IN: &str = include_str!("../../../../../docs/design/isle/render/world.json");

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Gathered {
        agent: usize,
        good: usize,
        count: u32,
    },
    Consumed {
        agent: usize,
        good: usize,
    },
    Invested {
        agent: usize,
        good: usize,
    },
    HandMade {
        agent: usize,
    },
    /// 投料者可能重复，各投一件记一次
    Completed {
        pos: [u8; 2],
        workers: Vec<usize>,
        output: u32,
    },
    Traded {
        from: usize,
        to: usize,
        give: (usize, u32),
        ask: (usize, u32),
        pos: [u8; 2],
    },
    Joined {
        agent: usize,
    },
    /// 从共同库存取出（`count` 为负）或存入；只有实时的世界会记
    Moved {
        agent: usize,
        good: usize,
        count: i32,
    },
}

pub struct Site {
    pub pos: [u8; 2],
    pub good: usize,
    /// 从哪一帧起存在、到哪一帧消失
    pub from: usize,
    pub until: usize,
}

impl Site {
    pub fn alive(&self, t: usize) -> bool {
        (self.from..self.until).contains(&t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deed {
    Wither,
    Sow,
}

/// 玩家动过的一次手，发生在第 `at` 帧结算之后。
pub struct Act {
    pub at: usize,
    pub deed: Deed,
    pub center: [u8; 2],
}

pub struct Pool {
    pub pos: [u8; 2],
    pub stock: [u32; 5],
}

pub struct Bench {
    pub pos: [u8; 2],
    pub inputs: usize,
}

pub struct Frame {
    pub people: Vec<[u8; 2]>,
    pub stock: Vec<[u32; 5]>,
    /// 食物、木材两项需求的满足程度，0–100
    pub needs: Vec<[u32; 2]>,
    pub sites: Vec<usize>,
    pub pools: Vec<Pool>,
    pub benches: Vec<Bench>,
    pub events: Vec<Event>,
}

/// 一场荒年的起点与目标。
pub struct Famine {
    pub number: u64,
    /// 从哪一帧开始
    pub from: usize,
    pub length: usize,
    /// 开局前平均几人挨饿
    pub usual: f32,
    /// 整局平均不超过几人挨饿就算赢
    pub line: f32,
}

#[derive(Resource)]
pub struct Record {
    /// 每重新开局一次加一，画面据此清场
    pub run: usize,
    pub famine: Option<Famine>,
    pub sites: Vec<Site>,
    pub frames: Vec<Frame>,
    pub acts: Vec<Act>,
}

/// 食物满足程度低于此值算挨饿，与实验口径相同。
pub const HUNGRY: u32 = 20;

impl Frame {
    pub fn hungry(&self) -> usize {
        self.needs.iter().filter(|n| n[0] < HUNGRY).count()
    }
}

type Parsed<T> = Result<T, String>;

fn list<'a>(v: &'a Value, what: &str) -> Parsed<&'a Vec<Value>> {
    v.as_array().ok_or_else(|| format!("{what} 应为数组"))
}

fn int(v: &Value, limit: u32, what: &str) -> Parsed<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n < limit)
        .ok_or_else(|| format!("{what} 应为小于 {limit} 的非负整数，实为 {v}"))
}

fn cell(x: &Value, y: &Value, size: u32) -> Parsed<[u8; 2]> {
    Ok([int(x, size, "坐标")? as u8, int(y, size, "坐标")? as u8])
}

fn stock(v: &Value) -> Parsed<[u32; 5]> {
    let all =
        list(v, "库存")?.iter().map(|n| int(n, 10_000, "库存")).collect::<Parsed<Vec<_>>>()?;
    all.try_into().map_err(|_| "库存应有 5 种".into())
}

fn event(v: &Value, people: u32, size: u32) -> Parsed<Event> {
    let at = |i: usize| v.get(i).unwrap_or(&Value::Null);
    let who = |v: &Value| int(v, people, "居民").map(|n| n as usize);
    let good = |v: &Value| int(v, 5, "物品").map(|n| n as usize);
    let count = |v: &Value| int(v, 1000, "数量");
    Ok(match at(0).as_str().unwrap_or("") {
        "g" => Event::Gathered { agent: who(at(1))?, good: good(at(2))?, count: count(at(3))? },
        "c" => Event::Consumed { agent: who(at(1))?, good: good(at(2))? },
        "i" => Event::Invested { agent: who(at(1))?, good: good(at(2))? },
        "h" => Event::HandMade { agent: who(at(1))? },
        "J" => Event::Joined { agent: who(at(1))? },
        "m" => Event::Completed {
            pos: cell(at(1), at(2), size)?,
            workers: list(at(3), "投料者")?.iter().map(who).collect::<Parsed<_>>()?,
            output: count(at(4))?,
        },
        "t" => Event::Traded {
            from: who(at(1))?,
            to: who(at(2))?,
            give: (good(at(3))?, count(at(4))?),
            ask: (good(at(5))?, count(at(6))?),
            pos: cell(at(7), at(8), size)?,
        },
        other => return Err(format!("未知事件 {other:?}")),
    })
}

fn frame(v: &Value, sites: usize, size: u32) -> Parsed<Frame> {
    let people =
        list(&v["p"], "p")?.iter().map(|p| cell(&p[0], &p[1], size)).collect::<Parsed<Vec<_>>>()?;
    let n = people.len() as u32;
    let needs = |v: &Value| Ok([int(&v[0], 101, "需求")?, int(&v[1], 101, "需求")?]);
    let out = Frame {
        stock: list(&v["s"], "s")?.iter().map(stock).collect::<Parsed<_>>()?,
        needs: list(&v["n"], "n")?.iter().map(needs).collect::<Parsed<_>>()?,
        sites: list(&v["k"], "k")?
            .iter()
            .map(|k| int(k, SITE_CAP as u32 + 1, "资源存量").map(|n| n as usize))
            .collect::<Parsed<_>>()?,
        pools: list(&v["o"], "o")?
            .iter()
            .map(|o| Ok(Pool { pos: cell(&o[0], &o[1], size)?, stock: stock(&o[3])? }))
            .collect::<Parsed<_>>()?,
        benches: list(&v["j"], "j")?
            .iter()
            .map(|j| {
                Ok(Bench {
                    pos: cell(&j[0], &j[1], size)?,
                    inputs: int(&j[2], 100, "投入")? as usize,
                })
            })
            .collect::<Parsed<_>>()?,
        events: list(&v["e"], "e")?.iter().map(|e| event(e, n, size)).collect::<Parsed<_>>()?,
        people,
    };
    let n = out.people.len();
    if n == 0 || out.stock.len() != n || out.needs.len() != n || out.sites.len() != sites {
        return Err("居民或资源点的数量前后不一致".into());
    }
    Ok(out)
}

impl Record {
    pub fn load(path: &Path) -> Parsed<Self> {
        Self::parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
    }

    pub fn parse(text: &str) -> Parsed<Self> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        // 地形按 16×16 塑形
        let size = int(&v["size"], 17, "size")?;
        if size != 16 {
            return Err(format!("只支持 16×16 的世界，实为 {size}"));
        }
        let sites = list(&v["sites"], "sites")?
            .iter()
            .map(|s| {
                let (pos, good) = (cell(&s[0], &s[1], size)?, int(&s[2], 4, "资源")? as usize);
                Ok(Site { pos, good, from: 0, until: usize::MAX })
            })
            .collect::<Parsed<Vec<_>>>()?;
        let frames = list(&v["frames"], "frames")?
            .iter()
            .enumerate()
            .map(|(i, f)| frame(f, sites.len(), size).map_err(|e| format!("第 {i} 帧：{e}")))
            .collect::<Parsed<Vec<_>>>()?;
        if frames.len() < 2 || frames.iter().any(|f| f.people.len() != frames[0].people.len()) {
            return Err("至少需要两帧，且居民人数不变".into());
        }
        Ok(Self { run: 0, famine: None, sites, frames, acts: Vec::new() })
    }

    pub fn last(&self) -> usize {
        self.frames.len() - 1
    }

    /// 某个时段还在的资源点有多少存货。
    pub fn left(&self, site: usize, t: usize) -> usize {
        let stock = self.frames[t].sites.get(site).copied().unwrap_or(0);
        if self.sites[site].alive(t) { stock } else { 0 }
    }

    /// 若干时段内平均每个时段有几人挨饿。
    pub fn hunger(&self, frames: Range<usize>) -> f32 {
        let part = &self.frames[frames];
        part.iter().map(Frame::hungry).sum::<usize>() as f32 / part.len().max(1) as f32
    }

    pub fn trades(&self, frames: Range<usize>) -> impl Iterator<Item = [u8; 2]> + '_ {
        self.frames[frames].iter().flat_map(|f| &f.events).filter_map(|e| match e {
            Event::Traded { pos, .. } => Some(*pos),
            _ => None,
        })
    }
}

/// 某位居民经历里的一条；连续的同类小事合并成一条。
pub struct Entry {
    pub from: usize,
    pub to: usize,
    pub text: String,
}

fn others(workers: &[usize], me: usize) -> String {
    let mut ids: Vec<_> = workers.iter().copied().filter(|&w| w != me).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.iter().map(|w| format!("{w} 号")).collect::<Vec<_>>().join("、")
}

/// 可合并的小事：动作、物品、累计数量。
type Small = Option<(&'static str, usize, u32)>;
/// 起止时段、小事，或已经写好的文字。
type Draft = (usize, usize, Small, String);

/// 截至 `upto` 的最近 `limit` 条经历，新的在前。
pub fn history(record: &Record, me: usize, upto: usize, limit: usize) -> Vec<Entry> {
    let mut out: Vec<Draft> = Vec::new();
    for (t, f) in record.frames[..=upto].iter().enumerate().rev() {
        for e in f.events.iter().rev() {
            let (small, text): (Small, String) = match e {
                Event::Gathered { agent, good, count } if *agent == me => {
                    (Some(("采了", *good, *count)), String::new())
                }
                Event::Consumed { agent, good } if *agent == me => {
                    (Some((if *good == 0 { "吃了" } else { "用掉" }, *good, 1)), String::new())
                }
                Event::Invested { agent, good } if *agent == me => {
                    (Some(("投入", *good, 1)), String::new())
                }
                Event::HandMade { agent } if *agent == me => (None, "独自动手做工具".into()),
                Event::Moved { agent, good, count } if *agent == me => {
                    let way =
                        if *count < 0 { "从共同库存取出" } else { "存进共同库存" };
                    (Some((way, *good, count.unsigned_abs())), String::new())
                }
                Event::Joined { agent } if *agent == me => (None, "加入一处共同库存".into()),
                Event::Completed { workers, output, .. } if workers.contains(&me) => {
                    let with = others(workers, me);
                    let text = if with.is_empty() {
                        format!("投的料做成了 {output} 件工具")
                    } else {
                        format!("与 {with}投的料做成了 {output} 件工具")
                    };
                    (None, text)
                }
                Event::Traded { from, to, give, ask, .. } if *from == me || *to == me => {
                    let (who, out, got) =
                        if *from == me { (to, give, ask) } else { (from, ask, give) };
                    let text = format!(
                        "用 {} 件{}换来 {who} 号的 {} 件{}",
                        out.1, GOODS[out.0], got.1, GOODS[got.0]
                    );
                    (None, text)
                }
                _ => continue,
            };
            if let (Some(new), Some(last)) = (&small, out.last_mut())
                && let Some(old) = &mut last.2
                && (old.0, old.1) == (new.0, new.1)
            {
                old.2 += new.2;
                last.0 = t;
                continue;
            }
            if out.len() == limit {
                return finish(out);
            }
            out.push((t, t, small, text));
        }
    }
    finish(out)
}

fn finish(all: Vec<Draft>) -> Vec<Entry> {
    all.into_iter()
        .map(|(from, to, small, text)| {
            let text =
                small.map_or(text, |(verb, good, n)| format!("{verb} {n} 件{}", GOODS[good]));
            Entry { from, to, text }
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn sample() -> Record {
        Record::parse(BUILT_IN).unwrap()
    }

    #[test]
    fn sample_matches_the_design() {
        let r = sample();
        assert_eq!((r.last(), r.sites.len(), r.frames[0].people.len()), (240, 70, 24));
        assert_eq!(r.trades(0..206).count(), 62);
        assert_eq!(r.frames[117].stock[0], [1, 0, 1, 5, 2]);
    }

    #[test]
    fn history_merges_repeats_and_stops_at_the_moment() {
        let h = history(&sample(), 0, 117, 5);
        let got: Vec<_> = h.iter().map(|e| (e.from, e.to, e.text.as_str())).collect();
        assert_eq!(got[0], (117, 117, "与 10 号、23 号投的料做成了 4 件工具"));
        assert_eq!(got[1], (114, 114, "采了 1 件食物"));
        assert_eq!(got[2], (103, 105, "采了 5 件铁"));
        assert_eq!(got[3], (101, 102, "投入 2 件铁"));
        assert_eq!(got[4], (100, 100, "采了 2 件铁"));
    }

    #[test]
    fn broken_records_are_refused() {
        let mut v: Value = serde_json::from_str(BUILT_IN).unwrap();
        v["frames"][3]["p"][0][0] = 16.into();
        assert!(Record::parse(&v.to_string()).err().unwrap().contains("第 3 帧"));
        assert!(Record::parse("{}").is_err());
        assert!(Record::parse("不是 JSON").is_err());
    }
}
