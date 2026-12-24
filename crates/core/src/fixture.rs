//! 第 3.2 节的手工轨迹。只用于测试、CLI 演示和界面验收，从不进入学习实验。

use crate::{Action, Pair, Scenario};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptedRound {
    pub pairs: Vec<Pair>,
    pub actions: Vec<Action>,
}

/// A、B、C、D 取每组第一人。三轮依次为 A↔D、A↔C、A↔B，其余人一律保留。
pub fn indirect_exchange(scenario: &Scenario) -> Vec<ScriptedRound> {
    let n = scenario.agents.len();
    let first =
        |g: u8| scenario.agents.iter().position(|a| a.group == g).expect("手工轨迹需要四组居民");
    let a = first(0);
    [3, 2, 1]
        .map(|g| {
            let partner = first(g);
            let rest: Vec<usize> = (0..n).filter(|&i| i != a && i != partner).collect();
            let mut pairs = vec![[a, partner]];
            pairs.extend(rest.as_chunks::<2>().0.iter().map(|p| [p[0], p[1]]));
            let mut actions = vec![Action::Keep; n];
            actions[a] = Action::Accept;
            actions[partner] = Action::Accept;
            ScriptedRound { pairs, actions }
        })
        .to_vec()
}
