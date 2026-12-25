//! 运行时：回合调度、随机流、控制、观察器、回放与存档。
//!
//! 每个运行实例只有一个写入者。CLI 与桌面端都只通过本包推进世界。

pub mod archive;
pub mod chain;
pub mod config;
pub mod control;
mod error;
pub mod experiment;
pub mod history;
pub mod metrics;
pub mod recorder;
pub mod report;
pub mod run;
mod session;
pub mod sim;
pub mod storage;
pub mod study;
pub mod view;
pub mod writer;

pub use config::Config;
pub use emergence_core as core;
pub use error::{Result, RuntimeError};
