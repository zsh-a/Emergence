//! 无界面命令行：单次运行、批量评估、归档验证与追溯。

mod bench;
mod commands;
mod play;
mod study;

use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "emergence-cli",
    version,
    about = "Emergence 无界面实验工具，场景由配置决定（E01～E03、M5、C1）"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// 训练一个世界并保存完整日志，可接着运行冻结评估分支
    Run {
        #[arg(long, default_value = "config/e01.toml")]
        config: PathBuf,
        #[arg(long, default_value_t = 0)]
        seed: u64,
        /// 训练轮数（E02、E03 为时段数），默认取配置
        #[arg(long)]
        rounds: Option<u64>,
        #[arg(long, default_value = "runs")]
        out: PathBuf,
        /// 训练后从同一状态分支，冻结参数再运行若干轮
        #[arg(long, default_value_t = 0)]
        eval_rounds: u64,
    },
    /// 多种子训练、冻结评估与配对比较
    Batch {
        #[arg(long, default_value = "config/e01.toml")]
        config: PathBuf,
        /// 使用锁定的报告种子，默认只用调试种子
        #[arg(long)]
        report: bool,
        /// 同时运行单因素消融
        #[arg(long)]
        ablations: bool,
        /// 并发世界数，默认等于逻辑核数
        #[arg(long, default_value_t = 0)]
        jobs: usize,
        #[arg(long, default_value = "runs")]
        out: PathBuf,
    },
    /// 真人试玩第一章：每轮停下来等你选择
    Play {
        #[arg(long, default_value = "config/c1.toml")]
        config: PathBuf,
        /// 村子编号；相同编号的开局完全相同，默认每次换一个
        #[arg(long)]
        seed: Option<u64>,
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
        rounds: u64,
        /// 达标所需的进餐次数
        #[arg(long, default_value_t = 13)]
        meals: u32,
    },
    /// 模拟玩家试玩：检查会玩的是否明显胜过不动脑的
    Playtest {
        #[arg(long, default_value = "config/c1.toml")]
        config: PathBuf,
        /// 使用锁定的报告种子，默认只用调试种子
        #[arg(long)]
        report: bool,
        /// 每局轮数
        #[arg(long, default_value_t = 60)]
        rounds: u64,
        /// 达标所需的进餐次数
        #[arg(long, default_value_t = 13)]
        meals: u32,
        /// 每个训练世界的局数，每局换一名居民
        #[arg(long, default_value_t = 12)]
        games: u64,
        /// 另存 JSON 结果
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 动一下统一世界：枯掉或种出麦田、投放工具、新开铁矿，与未改动的同一世界对比
    Shock {
        #[arg(long, default_value = "config/m5.toml")]
        config: PathBuf,
        /// 使用锁定的报告种子，默认只用调试种子
        #[arg(long)]
        report: bool,
        /// 每个训练世界的局数
        #[arg(long, default_value_t = 40, value_parser = clap::value_parser!(u64).range(2..))]
        games: u64,
        /// 另存 JSON 结果
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 模拟玩家打一场荒年：麦田接连枯掉，比较把有限的种子种在哪里、何时种
    Famine {
        #[arg(long, default_value = "config/m5.toml")]
        config: PathBuf,
        /// 使用锁定的报告种子，默认只用调试种子
        #[arg(long)]
        report: bool,
        /// 每个训练世界的局数
        #[arg(long, default_value_t = 24, value_parser = clap::value_parser!(u64).range(1..))]
        games: u64,
        /// 每局有几份麦种，一份种一片
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=5))]
        packs: u8,
        /// 达标线：整局比开局前平均最多多几人挨饿；默认取“随便种”的中位数
        #[arg(long, allow_negative_numbers = true)]
        line: Option<f64>,
        /// 另存 JSON 结果
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 模拟玩家打荒年：麦田枯掉前先发黄，比较救它与另种一片
    Rescue {
        #[arg(long, default_value = "config/m5.toml")]
        config: PathBuf,
        /// 使用锁定的报告种子，默认只用调试种子
        #[arg(long)]
        report: bool,
        /// 每个训练世界的局数
        #[arg(long, default_value_t = 24, value_parser = clap::value_parser!(u64).range(1..))]
        games: u64,
        /// 两种定价的达标线；默认各取“随便种”的中位数
        #[arg(long, num_args = 2, allow_negative_numbers = true)]
        lines: Option<Vec<f64>>,
        /// 另存 JSON 结果
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 校验归档并逐轮重演比对
    Verify { run: PathBuf },
    /// 回溯一次消费的取得链，或追踪一件物品
    Trace {
        run: PathBuf,
        /// 居民编号
        #[arg(long)]
        agent: Option<u32>,
        /// 从该轮起寻找
        #[arg(long, default_value_t = 1)]
        from: u64,
        /// 至少包含几次中转
        #[arg(long, default_value_t = 1)]
        min_relays: usize,
        /// 改为追踪某个物品批次
        #[arg(long)]
        batch: Option<u64>,
    },
    /// 逐步打印第 3.2 节的手工轨迹与资格迹数值
    Fixture {
        #[arg(long, default_value = "config/e01.toml")]
        config: PathBuf,
    },
    /// 测量整轮墙钟耗时、日志开销与暂停确认时延
    Bench {
        #[arg(long, default_value = "config/e01.toml")]
        config: PathBuf,
        #[arg(long, default_value_t = 20000)]
        rounds: u64,
    },
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .init();
    match commands::dispatch(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("错误：{e}");
            ExitCode::FAILURE
        }
    }
}
