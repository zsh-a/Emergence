use crate::SNAPSHOT_FORMAT;
use emergence_core::policy::{check_len, pick};
use emergence_core::{
    AgentId, BatchPolicy, Choice, Detail, LocalDecision, LocalTransition, PolicyError,
    PolicySnapshot, PrivateRng, UpdateRecord,
};

macro_rules! baseline {
    ($(#[$m:meta])* $name:ident, $kind:literal, $choose:expr) => {
        $(#[$m])*
        pub struct $name {
            rows: Vec<AgentId>,
        }

        impl $name {
            pub fn new(agents: &[AgentId]) -> Self {
                Self { rows: agents.to_vec() }
            }
        }

        impl BatchPolicy for $name {
            fn choose(
                &self,
                rows: &[LocalDecision],
                rngs: &mut [PrivateRng],
            ) -> Result<Vec<Choice>, PolicyError> {
                check_len("rngs", rows.len(), rngs.len())?;
                Ok(rows.iter().zip(rngs).map(|(row, rng)| $choose(row, rng)).collect())
            }

            fn learn(
                &mut self,
                rows: &[LocalTransition],
                next: &[Option<Choice>],
                _: Detail,
            ) -> Result<Vec<UpdateRecord>, PolicyError> {
                check_len("next", rows.len(), next.len())?;
                Ok(Vec::new())
            }

            fn snapshot(&self) -> Result<PolicySnapshot, PolicyError> {
                Ok(PolicySnapshot {
                    format: SNAPSHOT_FORMAT,
                    kind: $kind.into(),
                    framework: "none".into(),
                    backend: "none".into(),
                    device: "host".into(),
                    rows: self.rows.clone(),
                    tensors: None,
                })
            }
        }
    };
}

baseline!(
    /// 在合法动作中均匀采样，忽略 ε。
    UniformRandom,
    "random",
    |row: &LocalDecision, rng: &mut PrivateRng| {
        let legal = row.obs.legal();
        choice(row, legal, rng)
    }
);

baseline!(
    /// 仅在对方展示自己的消费品时同意，忽略 ε。
    Myopic,
    "myopic",
    |row: &LocalDecision, rng: &mut PrivateRng| {
        let wants = row.obs.legal()[1] && row.obs.shown == row.obs.target;
        choice(row, [!wants, wants], rng)
    }
);

fn choice(row: &LocalDecision, support: [bool; 2], rng: &mut PrivateRng) -> Choice {
    let count = support.iter().filter(|&&s| s).count() as f64;
    Choice {
        obs: row.obs,
        action: pick(support, rng),
        q: None,
        probabilities: support.map(|s| if s { 1.0 / count } else { 0.0 }),
        explored: false,
        tied: false,
    }
}
