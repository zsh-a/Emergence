//! E03 的关系指标与对照。观察器始终按真实身份统计，匿名只影响居民看到的内容。

use super::batch::{Condition, Contrast, Plan};
use super::sim::TickRecord;
use super::{Measure, Observer, Rule, Study, StudyConfig, WorldParams, world_error};
use crate::error::{Result, RuntimeError};
use emergence_core::AgentId;
use emergence_core::delivery::{
    Delivery, DeliveryEvent, DeliveryParams, OUTPUT, SoloReason, TICKS_PER_CYCLE, action_name,
    reciprocal, selfish,
};
use emergence_core::tabular::Environment;
use std::collections::BTreeMap;

const UTILITY: &str = "每周期效用";
const PROPOSED: &str = "委托率";
const RETURNED: &str = "平均返还";
const RESELECT: &str = "旧伙伴再选率";

#[derive(Clone, Copy, Default)]
struct Rate {
    hits: u64,
    total: u64,
}

impl Rate {
    fn add(&mut self, hit: bool) {
        self.hits += u64::from(hit);
        self.total += 1;
    }

    fn named(self, name: impl Into<String>) -> Measure {
        Measure::new(name, self.hits as f64, self.total as f64)
    }
}

#[derive(Default)]
pub struct DeliveryObserver {
    agents: f64,
    ticks: f64,
    utility: f64,
    proposed: Rate,
    accepted: Rate,
    returned: Rate,
    kept_promise: Rate,
    reselect: Rate,
    /// 按候选人上次交回的数量（0～3，末位为无记录）统计被选中的比例。
    by_history: [Rate; 5],
    /// 加工者返还量，按发起人上次交回加工者的数量分组：0、1、≥2、无记录。
    in_kind: [Rate; 4],
    /// 候选人上个周期是否刚委托过我：否、是。双方都已在候选集内，不受可达性影响。
    turn_taking: [Rate; 2],
    tick: u64,
    /// 最近一次把投入交给我的人与完成时段。
    last_client: BTreeMap<AgentId, (AgentId, u64)>,
    deliveries: u64,
    runs: u64,
    met: BTreeMap<AgentId, (Vec<AgentId>, Option<AgentId>)>,
    last_return: BTreeMap<(AgentId, AgentId), u8>,
    last_processor: BTreeMap<AgentId, AgentId>,
}

impl DeliveryObserver {
    fn chose(&mut self, agent: AgentId, target: Option<AgentId>) {
        let Some((candidates, previous)) = self.met.remove(&agent) else { return };
        self.proposed.add(target.is_some());
        for c in &candidates {
            let i = self.last_return.get(&(agent, *c)).map_or(4, |r| *r as usize);
            self.by_history[i].add(target == Some(*c));
            let client = self.last_client.get(&agent);
            let just = client.is_some_and(|(a, t)| a == c && self.tick - t <= 1);
            self.turn_taking[usize::from(just)].add(target == Some(*c));
        }
        // 只在确有选择余地且决定委托时统计，随机选择的期望为 0.5
        if let (Some(p), Some(t), 2) = (previous, target, candidates.len()) {
            self.reselect.add(p == t);
        }
    }
}

impl Observer<Delivery> for DeliveryObserver {
    fn observe(&mut self, world: &Delivery, record: &TickRecord<DeliveryEvent>) {
        self.agents = world.population() as f64;
        self.ticks += 1.0;
        self.tick = record.tick;
        self.utility += record.rewards.iter().sum::<f64>();
        for event in &record.events {
            match event {
                DeliveryEvent::Met { agent, candidates, previous } => {
                    self.met.insert(*agent, (candidates.clone(), *previous));
                }
                DeliveryEvent::Proposed(d) => self.chose(d.initiator, Some(d.processor)),
                DeliveryEvent::Solo { agent, reason, .. } => match reason {
                    SoloReason::Chosen => self.chose(*agent, None),
                    SoloReason::Declined => self.accepted.add(false),
                    SoloReason::LostDraw => {}
                },
                DeliveryEvent::Accepted(_) => self.accepted.add(true),
                DeliveryEvent::Drawn { .. } => {}
                DeliveryEvent::Delivered { deal, returned, .. } => {
                    self.returned.hits += u64::from(*returned);
                    self.returned.total += 1;
                    if let Some(p) = deal.promised {
                        self.kept_promise.add(*returned >= p);
                    }
                    let owed = self.last_return.get(&(deal.processor, deal.initiator));
                    let group = &mut self.in_kind[owed.map_or(3, |r| usize::from(*r).min(2))];
                    group.hits += u64::from(*returned);
                    group.total += 1;
                    self.deliveries += 1;
                    self.last_client.insert(deal.processor, (deal.initiator, record.tick));
                    let last = self.last_processor.insert(deal.initiator, deal.processor);
                    self.runs += u64::from(last != Some(deal.processor));
                    self.last_return.insert((deal.initiator, deal.processor), *returned);
                }
            }
        }
    }

    fn finish(self) -> Vec<Measure> {
        let cycles = self.ticks / TICKS_PER_CYCLE as f64;
        let mut out = vec![
            Measure::new(UTILITY, self.utility, self.agents * cycles),
            self.proposed.named(PROPOSED),
            self.accepted.named("接受率"),
            self.returned.named(RETURNED),
            self.kept_promise.named("履约率"),
            self.reselect.named(RESELECT),
            Measure::new("平均连续委托同一人次数", self.deliveries as f64, self.runs as f64),
        ];
        for (rate, name) in self.by_history.into_iter().zip(["0", "1", "2", "3", "无记录"]) {
            out.push(rate.named(format!("上次返还 {name} 时选中率")));
        }
        for (rate, name) in self.in_kind.into_iter().zip(["0", "1", "≥2", "无记录"]) {
            out.push(rate.named(format!("对方上次还我 {name} 时我的平均返还")));
        }
        let [other, just] = self.turn_taking;
        out.push(just.named("刚委托过我的候选人选中率"));
        out.push(other.named("其他候选人选中率"));
        out
    }
}

fn params(config: &StudyConfig) -> DeliveryParams {
    match &config.world {
        WorldParams::Delivery(p) => p.clone(),
        other => unreachable!("场景已按类型分派：{other:?}"),
    }
}

impl Study for Delivery {
    type Observer = DeliveryObserver;
    const TITLE: &'static str = "E03 延迟交付与长期合作";

    fn from_params(params: &WorldParams) -> Result<Self> {
        match params {
            WorldParams::Delivery(p) => Delivery::new(p.clone()).map_err(world_error),
            _ => Err(RuntimeError::Config("配置不是 E03 场景".into())),
        }
    }

    fn observer(&self) -> DeliveryObserver {
        DeliveryObserver::default()
    }

    fn rules() -> &'static [Rule] {
        &[
            Rule { key: "selfish", label: "单次自利参照", support: selfish },
            Rule { key: "reciprocal", label: "互惠参照规则", support: reciprocal },
        ]
    }

    fn plan(base: &StudyConfig) -> Plan {
        let mut conditions =
            vec![Condition { key: "main".into(), label: "主配置".into(), config: base.clone() }];
        let compare = |right: &str| Contrast {
            left: "main".into(),
            right: right.into(),
            measures: [UTILITY, PROPOSED, RETURNED].map(String::from).into(),
        };
        let mut contrasts = vec![compare("random"), compare("selfish")];
        let mut add = |key: &str, label: &str, change: &dyn Fn(&mut StudyConfig)| {
            let mut config = base.clone();
            change(&mut config);
            conditions.push(Condition { key: key.into(), label: label.into(), config });
            contrasts.push(compare(key));
        };
        let mut world = |key: &str, label: &str, change: fn(&mut DeliveryParams)| {
            add(key, label, &|c| {
                let mut p = params(c);
                change(&mut p);
                c.world = WorldParams::Delivery(p);
            });
        };
        world("anonymous", "匿名", |p| p.anonymous = true);
        world("forced", "强制随机配对", |p| p.forced_partner = true);
        world("no_promise", "无承诺", |p| (p.promises, p.enforced) = (false, false));
        world("enforced", "强制履约", |p| (p.promises, p.enforced) = (true, true));
        world("solo_equal", "单干产出相同", |p| p.solo_yield = OUTPUT);
        add("short", "短视（半衰期 1 时段）", &|c| c.policy.half_life_ticks = 1.0);
        add("zero_init", "零初值", &|c| c.policy.optimism_per_tick = 0.0);
        add("no_traces", "关闭资格迹", &|c| c.policy.lambda = 0.0);
        Plan { conditions, contrasts }
    }

    fn action_name(state: u32, action: u8) -> &'static str {
        action_name(state, action)
    }

    fn notes(base: &StudyConfig) -> Vec<String> {
        let solo = f64::from(params(base).solo_yield);
        vec![
            format!(
                "每 2 名居民每周期有 1 份投入。全部单干时每周期效用为 {:.2}，全部加工时为 {:.2}\
                 （加工收益如何分配不影响总量）",
                solo / 2.0,
                f64::from(OUTPUT) / 2.0
            ),
            "候选人为上次合作者加一名随机对象，顺序随机；旧伙伴再选率只统计决定委托且二者都可选的机会，\
             随机选择的期望为 0.5"
                .into(),
            "标准开局清空社会记忆，“继续运行”保留训练结束时的记忆".into(),
            format!("平均返还低于 {solo:.0} 时，委托对发起人不如单干；总效用上升本身不说明合作"),
            "强制履约是制度对照，不能作为信任的证据".into(),
        ]
    }

    fn story(records: &[TickRecord<DeliveryEvent>], agent: Option<AgentId>) -> Vec<String> {
        let mut history: BTreeMap<(AgentId, AgentId), Vec<String>> = BTreeMap::new();
        for r in records {
            for e in &r.events {
                let DeliveryEvent::Delivered { deal, returned, kept } = e else { continue };
                if agent.is_some_and(|a| a != deal.initiator && a != deal.processor) {
                    continue;
                }
                let pick = r.picks.iter().find(|p| p.cue.agent == deal.processor);
                let how = pick.map_or("自动履约".into(), |p| {
                    let q: Vec<String> = p.q[..4].iter().map(|q| format!("{q:.2}")).collect();
                    let mark = if p.explored { "，探索" } else { "" };
                    format!("返还 0～3 的估值 [{}]，概率 {:.3}{mark}", q.join(", "), p.probability)
                });
                let promise = deal.promised.map_or("无约定".into(), |p| format!("约定 {p}"));
                let (a, b) = (deal.initiator, deal.processor);
                history.entry((a.min(b), a.max(b))).or_default().push(format!(
                    "  第 {} 时段：{a} 委托 {b}，{promise}，返还 {returned}、留下 {kept}｜{how}",
                    r.tick
                ));
            }
        }
        let Some(((a, b), lines)) = history.into_iter().max_by_key(|(_, l)| l.len()) else {
            return vec!["记录范围内没有完成的委托".into()];
        };
        let shown = lines.len().min(12);
        let mut out = vec![format!(
            "交付最多的一对是 {a} 与 {b}，共 {} 次，以下为最后 {shown} 次：",
            lines.len()
        )];
        out.extend_from_slice(&lines[lines.len() - shown..]);
        out
    }
}
