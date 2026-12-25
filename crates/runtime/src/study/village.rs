//! C1 的观察指标、对照条件与可核对的经过。

use super::batch::{Condition, Contrast, Plan};
use super::playtest::Playable;
use super::staged::{StagedRecord, StagedSim};
use super::{Measure, Observer, Rule, Study, StudyConfig, SupportOf, WorldParams, world_error};
use crate::error::{Result, RuntimeError};
use emergence_core::AgentId;
use emergence_core::village::{
    GOODS, Reply, VISIT, Village, VillageEvent, VillageParams, agreeable, careful, direct, refuser,
};
use std::collections::BTreeMap;

const UTILITY: &str = "每轮效用";
const MEALS: &str = "每人每百轮进餐";
const DEALS: &str = "每人每百轮成交";
const RELAY: &str = "收下非需求物占比";
const AFTER_DEAL: &str = "拜访上次成交者的比例";
const AFTER_REFUSAL: &str = "拜访上次未成交者的比例";
const STRANGER: &str = "拜访没有往来者的比例";

#[derive(Default)]
pub struct VillageObserver {
    n: f64,
    ticks: f64,
    targets: Vec<u8>,
    utility: f64,
    meals: u64,
    deals: u64,
    relayed: u64,
    answered: u64,
    conflicts: u64,
    acts: [u64; 3],
    /// 观察器自行记录的往来结果，与居民是否有记忆无关。
    last: BTreeMap<(AgentId, AgentId), bool>,
    /// 拜访次数，按与对方最近一次结果分：成交、未成交、没有往来。
    visits: [f64; 3],
    /// 随机选人时同类对象的期望次数。
    chance: [f64; 3],
}

impl Observer<Village> for VillageObserver {
    fn observe(&mut self, world: &Village, record: &StagedRecord<VillageEvent>) {
        let others = world.villagers().len() as f64 - 1.0;
        self.ticks += 1.0;
        self.utility += record.rewards.iter().sum::<f64>() / self.n;
        for p in &record.plans {
            if let Some(&act) = p.choices.get(1) {
                self.acts[usize::from(act.min(VISIT))] += 1;
            }
        }
        let class = |last: &BTreeMap<_, bool>, a: AgentId, b: AgentId| {
            last.get(&(a, b)).map_or(2, |ok| usize::from(!ok))
        };
        for e in &record.events {
            match e {
                VillageEvent::Proposed(p) => {
                    self.visits[class(&self.last, p.from, p.to)] += 1.0;
                    for id in (0..self.n as u32).map(AgentId).filter(|id| *id != p.from) {
                        self.chance[class(&self.last, p.from, id)] += 1.0 / others;
                    }
                }
                VillageEvent::Answered { proposal: p, reply } => {
                    self.answered += 1;
                    self.conflicts += u64::from(*reply == Reply::Conflict);
                    let agreed = *reply == Reply::Accepted;
                    if agreed {
                        self.deals += 1;
                        for (who, got) in [(p.from, p.ask), (p.to, p.give)] {
                            let wants = self.targets[who.0 as usize] == got;
                            self.relayed += u64::from(!wants);
                        }
                    }
                    self.last.insert((p.from, p.to), agreed);
                    self.last.insert((p.to, p.from), agreed);
                }
                VillageEvent::Ate { .. } => self.meals += 1,
                VillageEvent::Replaced { agent } => {
                    self.last.retain(|(a, b), _| a != agent && b != agent);
                }
                _ => {}
            }
        }
    }

    fn finish(self) -> Vec<Measure> {
        let slots = self.ticks * self.n;
        let visits: f64 = self.visits.iter().sum();
        let mut out = vec![
            Measure::new(UTILITY, self.utility, self.ticks),
            Measure::new(MEALS, 100.0 * self.meals as f64, slots),
            Measure::new(DEALS, 200.0 * self.deals as f64, slots),
            Measure::new("提议成交率", self.deals as f64, self.answered as f64),
            Measure::new("系统冲突占提议", self.conflicts as f64, self.answered as f64),
            Measure::new(RELAY, self.relayed as f64, 2.0 * self.deals as f64),
            Measure::new("等待占比", self.acts[0] as f64, slots),
            Measure::new("生产占比", self.acts[1] as f64, slots),
            Measure::new("拜访占比", self.acts[2] as f64, slots),
        ];
        for (i, name) in [AFTER_DEAL, AFTER_REFUSAL, STRANGER].into_iter().enumerate() {
            out.push(Measure::new(name, self.visits[i], visits));
            out.push(Measure::new(format!("{name}·随机期望"), self.chance[i], visits));
        }
        out
    }
}

/// （编号, 名称, 相对主配置的改动）。
type Variant = (&'static str, &'static str, fn(&mut StudyConfig));

fn params(config: &mut StudyConfig) -> &mut VillageParams {
    match &mut config.world {
        WorldParams::Village(p) => p,
        other => unreachable!("场景已按类型分派：{other:?}"),
    }
}

impl Study for Village {
    type Sim = StagedSim<Self>;
    type Observer = VillageObserver;
    const TITLE: &'static str = "C1 第一位商人";

    fn from_params(params: &WorldParams, seed: u64) -> Result<Self> {
        match params {
            WorldParams::Village(p) => Village::new(p.clone(), seed).map_err(world_error),
            _ => Err(RuntimeError::Config("配置不是 C1 场景".into())),
        }
    }

    fn observer(&self) -> VillageObserver {
        VillageObserver {
            n: self.villagers().len() as f64,
            targets: self.villagers().iter().map(|v| v.target).collect(),
            ..VillageObserver::default()
        }
    }

    fn rules() -> &'static [Rule<SupportOf<Self>>] {
        &[
            Rule { key: "careful", label: "会记笔记", support: careful },
            Rule { key: "agreeable", label: "总是同意", support: agreeable },
            Rule { key: "direct", label: "直来直去", support: direct },
            Rule { key: "refuser", label: "来者皆拒", support: refuser },
        ]
    }

    fn plan(base: &StudyConfig) -> Plan {
        let variants: [Variant; 6] = [
            ("no_memory", "没有记忆", |c| params(c).memory = false),
            ("no_choice", "不能选人", |c| params(c).candidates = 1),
            ("free_reply", "点头不占时间", |c| params(c).reply_costs_round = false),
            ("one_slot", "一格携带", |c| params(c).slots = 1),
            ("no_traces", "关闭资格迹", |c| c.policy.lambda = 0.0),
            ("zero_init", "零初值", |c| c.policy.optimism_per_tick = 0.0),
        ];
        let main =
            Condition { key: "main".into(), label: "主配置".into(), config: base.clone() };
        let mut conditions = vec![main];
        let against = |right: &str| Contrast {
            left: "main".into(),
            right: right.into(),
            measures: [UTILITY, MEALS, DEALS, RELAY].map(String::from).into(),
        };
        let mut contrasts = vec![against("random"), against("careful"), against("agreeable")];
        for (key, label, change) in variants {
            let mut config = base.clone();
            change(&mut config);
            conditions.push(Condition { key: key.into(), label: label.into(), config });
            contrasts.push(against(key));
        }
        Plan { conditions, contrasts }
    }

    fn notes(base: &StudyConfig) -> Vec<String> {
        let mut base = base.clone();
        let p = params(&mut base).clone();
        vec![
            format!(
                "{} 人，每轮可拜访 {} 人中的一人，携带 {} 格；供需循环由种子打乱，需求不公开",
                4 * p.agents_per_group,
                p.candidates,
                p.slots
            ),
            "拜访比例须与“随机期望”相比：往来结果本身有多有少，不能直接看高低".into(),
        ]
    }

    fn story(records: &[StagedRecord<VillageEvent>], agent: Option<AgentId>) -> Vec<String> {
        let mine = |a: AgentId| agent.is_none_or(|x| x == a);
        let mut lines = Vec::new();
        for r in records.iter().rev().take(400) {
            for e in r.events.iter().rev() {
                let line = match e {
                    VillageEvent::Answered { proposal: p, reply } if mine(p.from) || mine(p.to) => {
                        let result = match reply {
                            Reply::Accepted => "成交",
                            Reply::Declined => "拒绝",
                            Reply::Missed => "错过",
                            Reply::Conflict => "冲突",
                        };
                        let [give, ask] = [p.give, p.ask].map(|g| GOODS[usize::from(g)]);
                        format!("{} 用{give}找 {} 换{ask}：{result}", p.from, p.to)
                    }
                    VillageEvent::Ate { agent } if mine(*agent) => format!("{agent} 吃上一餐"),
                    VillageEvent::Replaced { agent } if mine(*agent) => {
                        format!("{agent} 离开，换成新来者")
                    }
                    _ => continue,
                };
                lines.push(format!("第 {} 轮：{line}", r.tick));
            }
            if lines.len() >= 20 {
                break;
            }
        }
        if lines.is_empty() {
            lines.push("记录末尾没有往来".into());
        }
        lines.reverse();
        lines
    }
}

impl Playable for Village {
    fn newcomer(&mut self, me: AgentId) {
        Village::newcomer(self, me);
        self.settle_down();
    }

    fn borrow_reputation(&mut self, other: &Self, me: AgentId) {
        Village::borrow_reputation(self, other, me);
    }

    fn meals(record: &StagedRecord<VillageEvent>, me: AgentId) -> u32 {
        let ate = |e: &&VillageEvent| matches!(e, VillageEvent::Ate { agent } if *agent == me);
        record.events.iter().filter(ate).count() as u32
    }

    fn visitors(record: &StagedRecord<VillageEvent>, me: AgentId) -> u32 {
        let came = |e: &&VillageEvent| matches!(e, VillageEvent::Proposed(p) if p.to == me);
        record.events.iter().filter(came).count() as u32
    }
}
