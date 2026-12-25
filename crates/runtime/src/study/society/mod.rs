//! M5 统一世界的条件、口径说明与可核对的经过。

mod observer;

use super::batch::{Condition, Contrast, Plan};
use super::staged::{StagedRecord, StagedSim};
use super::{Rule, Study, StudyConfig, SupportOf, WorldParams, world_error};
use crate::error::{Result, RuntimeError};
use emergence_core::AgentId;
use emergence_core::society::{
    GOODS, KIND_NAMES, QUOTE, Reply, Society, SocietyEvent, SocietyParams, autarky, barter,
};
use observer::*;

fn params(config: &mut StudyConfig) -> &mut SocietyParams {
    match &mut config.world {
        WorldParams::Society(p) => p,
        other => unreachable!("场景已按类型分派：{other:?}"),
    }
}

/// （编号, 名称, 相对主配置的改动, 另需报告的指标）。
type Variant = (&'static str, &'static str, fn(&mut StudyConfig), &'static [&'static str]);

fn only(trade: bool, joint: bool, pool: bool) -> impl Fn(&mut StudyConfig) {
    move |c| {
        let p = params(c);
        (p.trade, p.joint, p.pool) = (trade, joint, pool);
    }
}

const VARIANTS: &[Variant] = &[
    // 逐项合并
    ("space", "只有空间", |c| only(false, false, false)(c), &[MAIN_SHARE, COMPLEMENTARY]),
    (
        "space_trade",
        "空间+报价",
        |c| only(true, false, false)(c),
        &[TRADES, FOREIGN, TRANSIT, COMPLEMENTARY],
    ),
    ("space_joint", "空间+联合生产", |c| only(false, true, false)(c), &[TEAM, TOOLED]),
    ("space_pool", "空间+资源池", |c| only(false, false, true)(c), &[MEMBERS, LASTING_ORGS]),
    // 从主配置逐项移除
    ("no_trade", "无报价", |c| params(c).trade = false, &[MAIN_SHARE, COMPLEMENTARY, TEAM]),
    ("no_joint", "无联合生产", |c| params(c).joint = false, &[TRADES, TOOLED]),
    ("no_pool", "无资源池", |c| params(c).pool = false, &[TRADES, TEAM, TOOLED]),
    ("single", "报价限 1 件", |c| params(c).max_quantity = 1, &[TRADES, FOREIGN]),
    (
        "free_reply",
        "回应不占时段",
        |c| params(c).reply_costs_tick = false,
        &[TRADES, FOREIGN, MEMBERS],
    ),
    ("no_team", "无团队产出优势", |c| params(c).team_advantage = false, &[TEAM, TOOLED]),
    ("one_shot", "资源池 24 时段解散", |c| params(c).pool_term = 24, &[MEMBERS, LASTING_ORGS]),
    ("no_retain", "共同产出不留存", |c| params(c).retain = false, &[MEMBERS, LASTING_ORGS]),
    ("no_share", "不共用工具", |c| params(c).share_tools = false, &[MEMBERS, TOOLED]),
    // 空间条件
    ("slow", "每时段走 1 格", |c| params(c).speed = 1, &[TRADES, FOREIGN, PLACE, COMPLEMENTARY]),
    ("fast", "每时段走 4 格", |c| params(c).speed = 4, &[TRADES, FOREIGN, PLACE, COMPLEMENTARY]),
    ("uniform", "资源均匀分布", |c| params(c).regional = false, &[TRADES, FOREIGN, COMPLEMENTARY]),
    // 学习
    ("no_traces", "关闭资格迹", |c| c.policy.lambda = 0.0, &[TRADES]),
    ("zero_init", "零初值", |c| c.policy.optimism_per_tick = 0.0, &[TRADES]),
];

impl Study for Society {
    type Sim = StagedSim<Self>;
    type Observer = SocietyObserver;
    const TITLE: &'static str = "M5 统一世界";

    fn from_params(params: &WorldParams, seed: u64) -> Result<Self> {
        match params {
            WorldParams::Society(p) => Society::new(p.clone(), seed).map_err(world_error),
            _ => Err(RuntimeError::Config("配置不是 M5 场景".into())),
        }
    }

    fn observer(&self) -> SocietyObserver {
        SocietyObserver::new(self)
    }

    fn rules() -> &'static [Rule<SupportOf<Self>>] {
        &[
            Rule { key: "autarky", label: "自给参照规则", support: autarky },
            Rule { key: "barter", label: "以物易物参照规则", support: barter },
        ]
    }

    fn plan(base: &StudyConfig) -> Plan {
        let named = |left: &str, right: &str, measures: &[&str]| Contrast {
            left: left.into(),
            right: right.into(),
            measures: std::iter::once(&UTILITY).chain(measures).map(|m| m.to_string()).collect(),
        };
        let main =
            Condition { key: "main".into(), label: "主配置".into(), config: base.clone() };
        let mut conditions = vec![main];
        let all = [TRADES, FOREIGN, TRANSIT, UNDONE, COMPLEMENTARY, TEAM, MEMBERS];
        let mut contrasts = vec![
            named("main", "random", &all),
            named("main", "autarky", &[FOREIGN, COMPLEMENTARY]),
            named("main", "barter", &[TRADES, FOREIGN]),
        ];
        for (key, label, change, measures) in VARIANTS {
            let mut config = base.clone();
            change(&mut config);
            conditions.push(Condition { key: (*key).into(), label: (*label).into(), config });
            contrasts.push(named("main", key, measures));
        }
        // 各项能力单独加到空间上时的作用
        contrasts.push(named("space_trade", "space", &[MAIN_SHARE, COMPLEMENTARY]));
        contrasts.push(named("space_joint", "space", &[TOOLED]));
        contrasts.push(named("space_pool", "space", &[TOOLED]));
        Plan { conditions, contrasts }
    }

    fn notes(base: &StudyConfig) -> Vec<String> {
        let mut base = base.clone();
        let p = params(&mut base).clone();
        vec![
            format!(
                "{} 人，{}×{} 网格；每个训练种子使用各自的地图，冻结评估沿用该地图与出生点",
                p.agents, p.size, p.size
            ),
            "来源按先进先出归因，不含工具；转手指交出的物品本身也是换来的".into(),
            "报价被拒只含对方看到、有能力接受却没有接受；对方缺货或走远不计入被拒，也不算系统冲突"
                .into(),
            format!(
                "“{PLACE}”高于“{PLACE_FLOW}”才说明成交比人流更集中；“{PARTNER}”高于“{PARTNER_FLOW}”才说明偏好特定对象"
            ),
            format!("“{UNDONE}”指 12 时段内把同种物品换回给同一人，这类成交不产生分工"),
            "持续生产组织：同一共同库存完工至少两次、首末相隔至少 24 时段、参与者至少两人".into(),
        ]
    }

    fn story(records: &[StagedRecord<SocietyEvent>], agent: Option<AgentId>) -> Vec<String> {
        let mine = |a: &AgentId| agent.is_none_or(|x| x == *a);
        let mut lines = deals(records, mine);
        lines.extend(team_work(records, mine));
        if lines.is_empty() {
            lines.push("记录范围内没有成交，也没有多人完成的生产".into());
        }
        lines
    }
}

/// 最后几笔成交，以及报价人在上一时段逐级采样的概率。
fn deals(records: &[StagedRecord<SocietyEvent>], mine: impl Fn(&AgentId) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    for pair in records.windows(2).rev() {
        for e in &pair[1].events {
            let SocietyEvent::Answered { proposal: p, reply: Reply::Accepted, pos } = e else {
                continue;
            };
            let Some(t) = p.terms.filter(|_| mine(&p.from) || mine(&p.to)) else { continue };
            let odds = |r: &StagedRecord<_>, a: AgentId| r.plans[a.0 as usize].probability();
            found.push(format!(
                "第 {} 时段 ({}, {})：{} 以 {} 件{} 换 {} 的 {} 件{}｜报价联合概率 {:.3}，接受概率 {:.3}",
                pair[1].tick,
                pos[0],
                pos[1],
                p.from,
                t.give_count,
                GOODS[usize::from(t.give)],
                p.to,
                t.ask_count,
                GOODS[usize::from(t.ask)],
                odds(&pair[0], p.from),
                pair[1].plans[p.to.0 as usize].stages.first().map_or(1.0, |s| s.probability),
            ));
            if let Some(s) = pair[0].plans[p.from.0 as usize].stages.iter().find(|s| s.stage == 1) {
                let at = |k: u8| s.options.iter().position(|o| *o == k).and_then(|i| s.q.get(i));
                let q: Vec<String> = (0..KIND_NAMES.len() as u8)
                    .filter_map(|k| at(k).map(|q| format!("{} {q:.2}", KIND_NAMES[usize::from(k)])))
                    .collect();
                debug_assert_eq!(s.choice, QUOTE);
                found.push(format!("    报价时的类型估值：{}", q.join("，")));
            }
        }
        if found.len() >= 10 {
            break;
        }
    }
    found
}

fn team_work(
    records: &[StagedRecord<SocietyEvent>],
    mine: impl Fn(&AgentId) -> bool,
) -> Vec<String> {
    let last = records.iter().rev().find_map(|r| {
        r.events.iter().find_map(|e| match e {
            SocietyEvent::Completed { pos, inputs, output }
                if inputs.iter().any(|i| i.worker != inputs[0].worker)
                    && inputs.iter().any(|i| mine(&i.worker)) =>
            {
                Some((r.tick, *pos, inputs, *output))
            }
            _ => None,
        })
    });
    let Some((tick, pos, inputs, output)) = last else { return Vec::new() };
    let parts: Vec<String> =
        inputs.iter().map(|i| format!("{} 投{}", i.worker, GOODS[usize::from(i.good)])).collect();
    vec![format!(
        "第 {tick} 时段 ({}, {})：多人完成一批工具，产出 {output} 件｜{}",
        pos[0],
        pos[1],
        parts.join("，")
    )]
}
