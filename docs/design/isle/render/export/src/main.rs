//! 导出一段统一世界的真实记录：先训练，再继续 240 个时段。在仓库根目录运行：
//! cargo run --release --manifest-path docs/design/isle/render/export/Cargo.toml -- 3 > world.json
use emergence_core::staged::StagedEnvironment;
use emergence_core::society::*;
use emergence_core::AgentId;
use emergence_runtime::sim::{Mode, Seeds};
use emergence_runtime::study::{Simulation, StudyConfig, batch, staged::StagedSim};
use serde_json::{Value, json};
use std::sync::Arc;
fn main() {
    let seed: u64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let c = Arc::new(StudyConfig::load("config/m5.toml".as_ref()).unwrap());
    let t = batch::train::<Society>(&c, seed).unwrap();
    let mode = Mode { learning: true, epsilon: Some(0.05), replaced: vec![] };
    let mut s = StagedSim::transplant(&t.policy().unwrap(), c, t.world().clone(), Seeds::same(seed + 9000), mode).unwrap();
    let start = s.world().tick();
    let sites: Vec<Value> = s.world().sites().iter().map(|x| json!([x.pos[0], x.pos[1], x.good])).collect();
    let mut frames = vec![];
    let snap = |w: &Society| json!({
        "p": w.residents().iter().map(|r| json!([r.pos[0], r.pos[1]])).collect::<Vec<_>>(),
        "s": w.residents().iter().map(|r| json!(r.stock)).collect::<Vec<_>>(),
        "n": w.residents().iter().map(|r| json!([r.needs[0]/100, r.needs[1]/100])).collect::<Vec<_>>(),
        "k": w.sites().iter().map(|x| x.stock).collect::<Vec<_>>(),
        "o": w.pools().values().map(|p| json!([p.pos[0], p.pos[1], p.members.len(), p.stock])).collect::<Vec<_>>(),
        "j": w.projects().iter().map(|p| json!([p.pos[0], p.pos[1], p.inputs.len()])).collect::<Vec<_>>(),
    });
    let mut first = snap(s.world()); first["e"] = json!([]); frames.push(first);
    for _ in 0..240 {
        let r = s.step().unwrap();
        let id = |a: &AgentId| a.0;
        let e: Vec<Value> = r.events.iter().filter_map(|e| Some(match e {
            SocietyEvent::Gathered { agent, good, count, tool } => json!(["g", id(agent), good, count, tool]),
            SocietyEvent::Consumed { agent, good } => json!(["c", id(agent), good]),
            SocietyEvent::Invested { agent, good, .. } => json!(["i", id(agent), good]),
            SocietyEvent::HandMade { agent } => json!(["h", id(agent)]),
            SocietyEvent::Completed { pos, inputs, output } => json!(["m", pos[0], pos[1], inputs.iter().map(|i| i.worker.0).collect::<Vec<_>>(), output]),
            SocietyEvent::Answered { proposal: p, reply: Reply::Accepted, pos } => match p.terms {
                Some(t) => json!(["t", id(&p.from), id(&p.to), t.give, t.give_count, t.ask, t.ask_count, pos[0], pos[1]]),
                None => return None,
            },
            SocietyEvent::Joined { agent, .. } => json!(["J", id(agent)]),
            _ => return None,
        })).collect();
        let mut f = snap(s.world()); f["e"] = json!(e); frames.push(f);
    }
    println!("{}", json!({"seed": seed, "start": start, "size": 16, "sites": sites, "frames": frames}));
}
