use emergence_core::{PolicyError, ScenarioError, SettleError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("配置无效：{0}")]
    Config(String),
    #[error(transparent)]
    Scenario(#[from] ScenarioError),
    #[error("结算失败：{0}")]
    Settle(#[from] SettleError),
    #[error("策略失败：{0}")]
    Policy(#[from] PolicyError),
    #[error("{context}：{source}")]
    Io { context: String, source: std::io::Error },
    #[error("归档损坏或不兼容：{0}")]
    Archive(String),
    #[error("磁盘空间不足：预计需要 {needed} 字节，可用 {available} 字节")]
    Space { needed: u64, available: u64 },
    #[error("{0}")]
    Unavailable(String),
}

pub type Result<T, E = RuntimeError> = std::result::Result<T, E>;

pub trait IoContext<T> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T>;
}

impl<T> IoContext<T> for std::io::Result<T> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|source| RuntimeError::Io { context: what(), source })
    }
}
