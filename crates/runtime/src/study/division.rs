//! E02 的观察指标与三因素对照。

use super::batch::{Condition, Contrast, Plan};
use super::sim::TickRecord;
use super::{Measure, Observer, Rule, Study, StudyConfig, WorldParams, world_error};
use crate::error::{Result, RuntimeError};
use emergence_core::AgentId;
use emergence_core::division::{
    ACTION_NAMES, CONSUME, Division, DivisionEvent, DivisionParams, FULL, GOODS, REST, autarky,
};
use emergence_core::tabular::Environment;

/// 生产时段少于此数的居民不计入专业化，避免只生产一次就得到 100%。
const MIN_PRACTICE: u64 = 50;
/// 主产品时段占比达到该值才算专业者。
const SPECIALIST: f64 = 0.75;

const UTILITY: &str = "每时段效用";
const MAIN_SHARE: &str = "主产品时段占比";
const COMPLEMENTARY: &str = "互补专业者占比";
const TRADES: &str = "每百对·时段成交";
const FOREIGN: &str = "他人产品消费占比";

#[derive(Default)]
pub struct DivisionObserver {
    ticks: f64,
    utility: f64,
    shortage: [f64; 2],
    practice: Vec<[u64; 2]>,
    units: [u64; 2],
    eaten: u64,
    foreign: u64,
    exchanges: u64,
    unanswered: u64,
    rests: u64,
}

impl Observer<Division> for DivisionObserver {
    fn observe(&mut self, world: &Division, record: &TickRecord<DivisionEvent>) {
        let n = world.population() as f64;
        self.practice.resize(world.population(), [0; 2]);
        self.ticks += 1.0;
        self.utility += record.rewards.iter().sum::<f64>() / n;
        for r in world.residents() {
            for g in 0..2 {
                self.shortage[g] += (1.0 - f64::from(r.needs[g]) / f64::from(FULL)) / n;
            }
        }
        self.rests += record.picks.iter().filter(|p| p.action == REST).count() as u64;
        for event in &record.events {
            match event {
                DivisionEvent::Produced { agent, good, units } => {
                    self.practice[agent.0 as usize][*good as usize] += 1;
                    self.units[*good as usize] += units.len() as u64;
                }
                DivisionEvent::Consumed { agent, unit, .. } => {
                    self.eaten += 1;
                    self.foreign += u64::from(unit.producer != *agent);
                }
                DivisionEvent::Exchanged { .. } => self.exchanges += 1,
                DivisionEvent::Unanswered { .. } => self.unanswered += 1,
                DivisionEvent::Offered { .. } => {}
            }
        }
    }

    fn finish(self) -> Vec<Measure> {
        let n = self.practice.len() as f64;
        let slots = self.ticks * n;
        let active: Vec<[u64; 2]> =
            self.practice.iter().copied().filter(|p| p[0] + p[1] >= MIN_PRACTICE).collect();
        let share = |p: &[u64; 2], g: usize| p[g] as f64 / (p[0] + p[1]) as f64;
        let main: f64 = active.iter().map(|p| share(p, 0).max(share(p, 1))).sum();
        let experts = |g| active.iter().filter(|p| share(p, g) >= SPECIALIST).count();
        let producing: u64 = self.practice.iter().flatten().sum();
        let (low, high) = (self.units[0].min(self.units[1]), self.units[0].max(self.units[1]));
        let sought = self.unanswered + 2 * self.exchanges;
        vec![
            Measure::new(UTILITY, self.utility, self.ticks),
            Measure::new("食物缺口", self.shortage[0], self.ticks),
            Measure::new("燃料缺口", self.shortage[1], self.ticks),
            Measure::new(MAIN_SHARE, main, active.len() as f64),
            // 只有两类专业者同时存在才算互补，全体偏向一种产品时为 0
            Measure::new(COMPLEMENTARY, 2.0 * experts(0).min(experts(1)) as f64, n),
            Measure::new("两类产量之比（少/多）", low as f64, high as f64),
            Measure::new(FOREIGN, self.foreign as f64, self.eaten as f64),
            Measure::new(TRADES, 100.0 * self.exchanges as f64, slots / 2.0),
            Measure::new("交换提议落空率", self.unanswered as f64, sought as f64),
            Measure::new("生产时段占比", producing as f64, slots),
            Measure::new("休息时段占比", self.rests as f64, slots),
            Measure::new("生产过少未计人数", n - active.len() as f64, 1.0),
        ]
    }
}

fn params(config: &StudyConfig) -> DivisionParams {
    match &config.world {
        WorldParams::Division(p) => p.clone(),
        other => unreachable!("场景已按类型分派：{other:?}"),
    }
}

impl Study for Division {
    type Observer = DivisionObserver;
    const TITLE: &'static str = "E02 分工是否值得";

    fn from_params(params: &WorldParams) -> Result<Self> {
        match params {
            WorldParams::Division(p) => Division::new(p.clone()).map_err(world_error),
            _ => Err(RuntimeError::Config("配置不是 E02 场景".into())),
        }
    }

    fn observer(&self) -> DivisionObserver {
        DivisionObserver::default()
    }

    fn rules() -> &'static [Rule] {
        &[Rule { key: "autarky", label: "自给参照规则", support: autarky }]
    }

    fn plan(base: &StudyConfig) -> Plan {
        let main = params(base);
        let mut conditions = Vec::new();
        let mut contrasts = Vec::new();
        let with = |efficiency: [f64; 2], skill: bool, exchange: bool| {
            let mut c = base.clone();
            c.world = WorldParams::Division(DivisionParams {
                efficiency,
                skill,
                exchange,
                ..main.clone()
            });
            c
        };
        let mut add = |key: String, label: String, config: StudyConfig| {
            conditions.push(Condition { key, label, config });
        };
        add("main".into(), "主配置".into(), base.clone());
        let all = [UTILITY, MAIN_SHARE, COMPLEMENTARY, FOREIGN];
        let compare = |left: &str, right: &str, measures: &[&str]| Contrast {
            left: left.into(),
            right: right.into(),
            measures: measures.iter().map(|m| m.to_string()).collect(),
        };
        contrasts.push(compare("main", "random", &all));
        contrasts.push(compare("main", "autarky", &[UTILITY]));
        // 三因素完整组合；补充组只把弱项效率降到 0.5
        let levels = [("同质", [1.0, 1.0]), ("差异", [1.5, 1.0]), ("补充·强差异", [1.5, 0.5])];
        for (name, efficiency) in levels {
            for skill in [false, true] {
                let label = format!("{name}{}", if skill { "+熟练" } else { "" });
                let cell = |on: bool| {
                    if (efficiency, skill, on) == (main.efficiency, main.skill, main.exchange) {
                        "main".to_owned()
                    } else {
                        format!("{label}{}", if on { "+交换" } else { "" })
                    }
                };
                for on in [true, false] {
                    if cell(on) != "main" {
                        add(cell(on), cell(on), with(efficiency, skill, on));
                    }
                }
                contrasts.push(compare(&cell(true), &cell(false), &all));
            }
        }
        // 撮合过稀时的独立对照：允许对上一时段的报价作出回应
        for (without, solo, efficiency, skill) in [
            ("main", "差异+熟练", main.efficiency, main.skill),
            ("补充·强差异+交换", "补充·强差异", [1.5, 0.5], false),
            ("补充·强差异+熟练+交换", "补充·强差异+熟练", [1.5, 0.5], true),
        ] {
            let mut c = with(efficiency, skill, true);
            if let WorldParams::Division(p) = &mut c.world {
                p.reply = true;
            }
            let label = if without == "main" { "主配置" } else { without };
            let key = format!("{label}+回应");
            add(key.clone(), key.clone(), c);
            contrasts.push(compare(&key, without, &all));
            contrasts.push(compare(&key, solo, &all));
        }
        let mut variant = |key: &str, label: &str, change: fn(&mut StudyConfig)| {
            let mut c = base.clone();
            change(&mut c);
            add(key.into(), label.into(), c);
            contrasts.push(compare("main", key, &[UTILITY, COMPLEMENTARY]));
        };
        variant("no_traces", "关闭资格迹", |c| c.policy.lambda = 0.0);
        variant("zero_init", "零初值", |c| c.policy.optimism_per_tick = 0.0);
        variant("long", "半衰期 24 时段", |c| c.policy.half_life_ticks = 24.0);
        variant("short", "半衰期 1 时段", |c| c.policy.half_life_ticks = 1.0);
        Plan { conditions, contrasts }
    }

    fn action_name(_: u32, action: u8) -> &'static str {
        ACTION_NAMES[action as usize]
    }

    fn notes(base: &StudyConfig) -> Vec<String> {
        let p = params(base);
        let (strong, weak) =
            (p.efficiency[0].max(p.efficiency[1]), p.efficiency[0].min(p.efficiency[1]));
        vec![
            format!(
                "无熟练度时，自产 1 单位弱项需 {:.2} 时段；生产 1 单位强项再换需 {:.2} 时段\
                 （一次交换占双方各 1 时段）。补充组弱项效率 0.5 时分别为 2.00 与 {:.2}",
                1.0 / weak,
                1.0 / strong + 1.0,
                1.0 / 1.5 + 1.0
            ),
            "同质存货按先进先出交出与消费，来源统计依赖这一归因假设".into(),
            format!(
                "主产品占比只统计生产满 {MIN_PRACTICE} 时段的居民；专业者指占比不低于 {SPECIALIST}"
            ),
        ]
    }

    fn story(records: &[TickRecord<DivisionEvent>], agent: Option<AgentId>) -> Vec<String> {
        let found = records.iter().flat_map(|r| &r.events).find_map(|e| match e {
            DivisionEvent::Consumed { agent: a, unit, .. }
                if unit.producer != *a && agent.is_none_or(|x| x == *a) =>
            {
                Some(*unit)
            }
            _ => None,
        });
        let Some(unit) = found else {
            return vec!["记录范围内没有人消费过他人的产品".into()];
        };
        let mut lines = vec![format!("批次 {} 的经过：", unit.batch)];
        for r in records {
            for e in &r.events {
                match e {
                    DivisionEvent::Produced { agent, good, units } if units.contains(&unit) => {
                        lines.push(format!(
                            "  第 {} 时段：{agent} 生产{}",
                            r.tick, GOODS[*good as usize]
                        ));
                    }
                    DivisionEvent::Exchanged { agents: [f, u], given } if given.contains(&unit) => {
                        lines.push(format!("  第 {} 时段：{f} 以食物换 {u} 的燃料", r.tick));
                        for p in r.picks.iter().filter(|p| p.cue.agent == *f || p.cue.agent == *u) {
                            lines.push(format!(
                                "    {} 选择{}，概率 {:.3}{}",
                                p.cue.agent,
                                ACTION_NAMES[p.action as usize],
                                p.probability,
                                if p.explored { "，探索" } else { "" }
                            ));
                        }
                    }
                    DivisionEvent::Consumed { agent, good, unit: eaten } if *eaten == unit => {
                        lines.push(format!(
                            "  第 {} 时段：{agent} {}",
                            r.tick,
                            ACTION_NAMES[(CONSUME + good) as usize]
                        ));
                    }
                    _ => {}
                }
            }
        }
        lines
    }
}
