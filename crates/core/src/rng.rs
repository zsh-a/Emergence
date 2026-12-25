//! 按“种子、用途、轮次、主体”寻址的随机流。
//!
//! 每次使用都从地址重新生成一条流，因此某个世界多抽一次动作，
//! 不会改变它后续的配对或其他居民的抽样。流位置完全由轮次决定，
//! 检查点无需保存额外的生成器状态。

use rand_chacha::ChaCha8Rng;
use rand_chacha::rand_core::{RngCore, SeedableRng};

pub const RNG_ALGORITHM: &str = "chacha8/key=(seed,purpose,round,subject)/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
pub enum Purpose {
    Matching = 1,
    Policy = 2,
    Evaluation = 3,
    Bootstrap = 4,
    /// 多人争用同一对象时的抽签。
    Conflict = 5,
    /// 地图与出生点。
    Map = 6,
}

pub struct PrivateRng(ChaCha8Rng);

impl PrivateRng {
    pub fn at(seed: u64, purpose: Purpose, round: u64, subject: u64) -> Self {
        let mut key = [0u8; 32];
        for (slot, word) in
            key.as_chunks_mut::<8>().0.iter_mut().zip([seed, purpose as u64, round, subject])
        {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        Self(ChaCha8Rng::from_seed(key))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0.next_u64()
    }

    /// [0, 1) 上的均匀分布。
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// [0, n) 上的无偏整数。
    pub fn below(&mut self, n: usize) -> usize {
        assert!(n > 0, "空集合无法抽样");
        let n = n as u64;
        let limit = u64::MAX - u64::MAX % n;
        loop {
            let x = self.next_u64();
            if x < limit {
                return (x % n) as usize;
            }
        }
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

/// 从主种子派生一个子种子。限制在 63 位内，以便写入 TOML 清单。
pub fn derive_seed(seed: u64, purpose: Purpose, index: u64) -> u64 {
    PrivateRng::at(seed, purpose, u64::MAX, index).next_u64() >> 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_determines_stream() {
        let draw = |s, p, r, a| PrivateRng::at(s, p, r, a).next_u64();
        let base = draw(1, Purpose::Policy, 5, 3);
        assert_eq!(base, draw(1, Purpose::Policy, 5, 3));
        assert_ne!(base, draw(2, Purpose::Policy, 5, 3));
        assert_ne!(base, draw(1, Purpose::Matching, 5, 3));
        assert_ne!(base, draw(1, Purpose::Policy, 6, 3));
        assert_ne!(base, draw(1, Purpose::Policy, 5, 4));
    }

    #[test]
    fn below_is_roughly_uniform() {
        let mut rng = PrivateRng::at(7, Purpose::Matching, 0, 0);
        let mut hits = [0u32; 3];
        for _ in 0..30_000 {
            hits[rng.below(3)] += 1;
        }
        assert!(hits.iter().all(|&h| (9_600..10_400).contains(&h)), "{hits:?}");
    }
}
