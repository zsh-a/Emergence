use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id {
    ($(#[$m:meta])* $name:ident($inner:ty), $prefix:literal) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(pub $inner);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    };
}

id!(
    /// 稳定的居民编号，不等于张量行号。
    AgentId(u32),
    "A"
);
id!(
    /// 物品品类 G0～G3。
    ItemKind(u8),
    "G"
);
id!(
    /// 单件物品的批次号，全世界唯一。
    BatchId(u64),
    "#"
);
id!(EventId(u64), "e");
id!(DecisionId(u64), "d");

impl ItemKind {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// 一件具体的物品。单携带位使它的来源可以逐笔追溯。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Item {
    pub batch: BatchId,
    pub kind: ItemKind,
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.kind, self.batch)
    }
}
