//! 正在往下走的世界：每结算一个时段就追加一帧记录，画面只读记录。

use crate::record::{Act, Bench, Deed, Event, Frame, Pool, Record, Site};
use bevy::prelude::Resource;
use emergence_runtime::core::AgentId;
use emergence_runtime::core::society::{FOOD, Pos, Reply, Society, SocietyEvent};
use emergence_runtime::sim::{Mode, Seeds};
use emergence_runtime::study::staged::{StagedSim, StagedSnapshot};
use emergence_runtime::study::{Simulation, StudyConfig, batch};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// 随程序打包的居民：由 `isle --train 21 --save` 生成。
/// 选 21 号，是因为它对枯掉与种下麦田的反应都明显；各世界差别很大，有的几乎没有变化。
const BUILT_IN: &[u8] = include_bytes!("../../../assets/isle/start.bin");
const CONFIG: &str = include_str!("../../../../../config/m5.toml");
/// 打开时先过这么多时段，小路与时间轴才有内容，也有动手前的日子可比。
pub const PROLOGUE: usize = 120;

/// 训练好、可以接着过日子的世界。
#[derive(Serialize, Deserialize)]
pub struct Start {
    /// 训练所用的配置，JSON
    config: String,
    state: StagedSnapshot<Society>,
}

/// 到第 `at` 帧自动动手。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Planned {
    pub at: usize,
    pub deed: Deed,
    pub center: [u8; 2],
}

pub fn parse_plan(text: &str) -> Result<Planned, String> {
    let bad = || "格式应为 wither:列,行@时段 或 sow:列,行@时段".to_string();
    let (deed, rest) = text.split_once(':').ok_or_else(bad)?;
    let (place, at) = rest.split_once('@').ok_or_else(bad)?;
    let (x, y) = place.split_once(',').ok_or_else(bad)?;
    let deed = match deed {
        "wither" => Deed::Wither,
        "sow" => Deed::Sow,
        _ => return Err(bad()),
    };
    let cell = |s: &str| s.parse::<u8>().ok().filter(|&n| n < 16).ok_or_else(bad);
    Ok(Planned { at: at.parse().map_err(|_| bad())?, deed, center: [cell(x)?, cell(y)?] })
}

#[derive(Resource)]
pub struct Live {
    sim: Mutex<StagedSim<Society>>,
    plans: Vec<Planned>,
    /// 一次种下几格，与开局时最密的那片一样大
    pub plot: usize,
}

fn told(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn cell(pos: Pos) -> [u8; 2] {
    pos.map(|v| v as u8)
}

impl Start {
    pub fn built_in() -> Result<Self, String> {
        postcard::from_bytes(BUILT_IN).map_err(|e| format!("内置的居民与本程序不匹配：{e}"))
    }

    pub fn train(seed: u64) -> Result<Self, String> {
        let config: StudyConfig = StudyConfig::parse(CONFIG).map_err(told)?;
        eprintln!("正在训练 {} 个时段……", config.experiment.training_ticks);
        let config = Arc::new(config);
        let trained = batch::train::<Society>(&config, seed).map_err(told)?;
        let epsilon = Some(config.policy.epsilon_end);
        let mode = Mode { learning: true, epsilon, replaced: Vec::new() };
        let policy = trained.policy().map_err(told)?;
        let world = trained.world().clone();
        let sim =
            StagedSim::transplant(&policy, config.clone(), world, Seeds::same(seed + 9000), mode);
        let state = sim.and_then(|s| s.snapshot()).map_err(told)?;
        Ok(Self { config: serde_json::to_string(&*config).map_err(told)?, state })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let bytes = postcard::to_allocvec(self).map_err(told)?;
        std::fs::write(path, bytes).map_err(told)
    }

    /// 接着过日子，至少走到第 `until` 帧。
    pub fn open(self, until: usize, plans: Vec<Planned>) -> Result<(Live, Record), String> {
        let config: StudyConfig = serde_json::from_str(&self.config).map_err(told)?;
        config.validate().map_err(told)?;
        let world = &self.state.world;
        if world.params().size != 16 {
            return Err("只支持 16×16 的世界".into());
        }
        let sites = world.sites().iter().map(|s| Site {
            pos: cell(s.pos),
            good: s.good.into(),
            from: 0,
            until: usize::MAX,
        });
        let mut record = Record { sites: sites.collect(), frames: Vec::new(), acts: Vec::new() };
        record.frames.push(frame(world, &record.sites, Vec::new()));
        let plot = world.largest_field();
        let sim = StagedSim::restore(Arc::new(config), self.state).map_err(told)?;
        let mut live = Live { sim: Mutex::new(sim), plans, plot };
        live.reach(until.max(PROLOGUE), &mut record)?;
        Ok((live, record))
    }
}

/// 结算后的世界与刚发生的事。
fn frame(world: &Society, sites: &[Site], events: Vec<Event>) -> Frame {
    // 一格最多一处资源，按位置找
    let mut stock = [[0; 16]; 16];
    for s in world.sites() {
        stock[usize::from(s.pos[0])][usize::from(s.pos[1])] = s.stock as usize;
    }
    let left = |s: &Site| match s.until {
        usize::MAX => stock[usize::from(s.pos[0])][usize::from(s.pos[1])],
        _ => 0,
    };
    let people = world.residents();
    Frame {
        people: people.iter().map(|r| cell(r.pos)).collect(),
        stock: people.iter().map(|r| r.stock).collect(),
        needs: people.iter().map(|r| r.needs.map(|n| n / 100)).collect(),
        sites: sites.iter().map(left).collect(),
        pools: world.pools().values().map(|p| Pool { pos: cell(p.pos), stock: p.stock }).collect(),
        benches: world
            .projects()
            .iter()
            .map(|p| Bench { pos: cell(p.pos), inputs: p.inputs.len() })
            .collect(),
        events,
    }
}

fn event(e: &SocietyEvent) -> Option<Event> {
    let id = |a: &AgentId| a.0 as usize;
    Some(match e {
        SocietyEvent::Gathered { agent, good, count, .. } => {
            Event::Gathered { agent: id(agent), good: (*good).into(), count: *count }
        }
        SocietyEvent::Consumed { agent, good } => {
            Event::Consumed { agent: id(agent), good: (*good).into() }
        }
        SocietyEvent::Invested { agent, good, .. } => {
            Event::Invested { agent: id(agent), good: (*good).into() }
        }
        SocietyEvent::HandMade { agent } => Event::HandMade { agent: id(agent) },
        SocietyEvent::Completed { pos, inputs, output } => Event::Completed {
            pos: cell(*pos),
            workers: inputs.iter().map(|i| id(&i.worker)).collect(),
            output: *output,
        },
        SocietyEvent::Answered { proposal: p, reply: Reply::Accepted, pos } => {
            let t = p.terms?;
            Event::Traded {
                from: id(&p.from),
                to: id(&p.to),
                give: (t.give.into(), t.give_count.into()),
                ask: (t.ask.into(), t.ask_count.into()),
                pos: cell(*pos),
            }
        }
        SocietyEvent::Joined { agent, .. } => Event::Joined { agent: id(agent) },
        _ => return None,
    })
}

impl Live {
    fn sim(&mut self) -> &mut StagedSim<Society> {
        // 只有主线程使用，不会中毒
        self.sim.get_mut().unwrap_or_else(|e| e.into_inner())
    }

    /// 让世界走到第 `last` 帧。
    pub fn reach(&mut self, last: usize, record: &mut Record) -> Result<(), String> {
        while record.last() < last {
            let due: Vec<Planned> =
                self.plans.iter().filter(|p| p.at == record.last()).copied().collect();
            for p in due {
                self.act(p.deed, p.center, record)?;
            }
            let r = self.sim().step().map_err(told)?;
            let events = r.events.iter().filter_map(event).collect();
            let next = frame(self.sim().world(), &record.sites, events);
            record.frames.push(next);
        }
        Ok(())
    }

    /// 在 `center` 动手会影响哪些格子。
    pub fn aim(&mut self, deed: Deed, center: [u8; 2]) -> Vec<[u8; 2]> {
        let (at, plot) = (center.map(u16::from), self.plot);
        let world = self.sim().world();
        let tiles = match deed {
            Deed::Wither => world.field(at),
            Deed::Sow => world.vacant(at, plot),
        };
        tiles.into_iter().map(cell).collect()
    }

    /// 改动从下一个时段起影响居民。没有可改的格子时返回假。
    pub fn act(
        &mut self,
        deed: Deed,
        center: [u8; 2],
        record: &mut Record,
    ) -> Result<bool, String> {
        let tiles = self.aim(deed, center);
        if tiles.is_empty() {
            return Ok(false);
        }
        let real: Vec<Pos> = tiles.iter().map(|t| t.map(u16::from)).collect();
        let change = |w: &mut Society| match deed {
            Deed::Wither => w.close(&real),
            Deed::Sow => w.open(FOOD, &real),
        };
        self.sim().alter(change).map_err(told)?;
        let at = record.last();
        match deed {
            Deed::Wither => {
                let gone = |s: &&mut Site| s.until == usize::MAX && tiles.contains(&s.pos);
                record.sites.iter_mut().filter(gone).for_each(|s| s.until = at);
            }
            Deed::Sow => {
                let new = |&pos: &[u8; 2]| Site { pos, good: FOOD, from: at, until: usize::MAX };
                record.sites.extend(tiles.iter().map(new));
                let full = crate::record::SITE_CAP;
                record.frames[at].sites.extend(tiles.iter().map(|_| full));
            }
        }
        record.acts.push(Act { at, deed, center });
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begin(plans: Vec<Planned>) -> (Live, Record) {
        Start::built_in().unwrap().open(0, plans).unwrap()
    }

    #[test]
    fn the_same_start_gives_the_same_days() {
        let (_, a) = begin(vec![]);
        let (_, b) = begin(vec![]);
        assert_eq!((a.last(), a.frames[0].people.len()), (PROLOGUE, 24));
        for (x, y) in a.frames.iter().zip(&b.frames) {
            assert!(x.people == y.people && x.events == y.events && x.needs == y.needs);
        }
        assert!(a.frames.iter().any(|f| !f.events.is_empty()));
    }

    #[test]
    fn withered_and_sown_fields_follow_the_world() {
        let (mut live, mut r) = begin(vec![]);
        let before = r.sites.len();
        let field = r.sites.iter().find(|s| s.good == FOOD).unwrap().pos;
        let hit = live.aim(Deed::Wither, field);
        assert!(hit.contains(&field));
        assert!(live.act(Deed::Wither, field, &mut r).unwrap());
        // 过去的画面里麦田仍在，从此刻起消失
        let site = r.sites.iter().position(|s| s.pos == field).unwrap();
        assert!(r.sites[site].alive(PROLOGUE - 1) && !r.sites[site].alive(PROLOGUE));
        assert!(!live.act(Deed::Wither, field, &mut r).unwrap(), "同一片不能枯两次");
        live.reach(PROLOGUE + 30, &mut r).unwrap();
        assert_eq!(r.left(site, PROLOGUE + 30), 0);

        // 在原地重新种上
        assert!(live.act(Deed::Sow, field, &mut r).unwrap());
        assert_eq!(r.sites.len(), before + live.plot);
        let new = r.sites.iter().rposition(|s| s.pos == field).unwrap();
        assert!(new >= before);
        assert_eq!((r.left(new, PROLOGUE + 29), r.left(new, PROLOGUE + 30)), (0, 6));
        live.reach(PROLOGUE + 60, &mut r).unwrap();
        // 画面上的存货与世界一致
        let world = live.sim().world().sites();
        for (i, s) in r.sites.iter().enumerate().filter(|(_, s)| s.until == usize::MAX) {
            let real = world.iter().find(|w| cell(w.pos) == s.pos).unwrap();
            assert_eq!(r.left(i, r.last()), real.stock as usize);
        }
        assert_eq!(world.len(), r.sites.iter().filter(|s| s.until == usize::MAX).count());
    }

    #[test]
    fn plans_are_checked_and_run_on_time() {
        let plan = parse_plan("sow:8,8@60").unwrap();
        assert_eq!(plan, Planned { at: 60, deed: Deed::Sow, center: [8, 8] });
        for bad in ["sow:8,16@60", "burn:1,1@2", "sow:1@2", ""] {
            assert!(parse_plan(bad).is_err());
        }
        let (_, r) = begin(vec![plan]);
        assert_eq!(r.acts.iter().map(|a| a.at).collect::<Vec<_>>(), [60]);
    }
}
