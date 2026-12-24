//! 固定条件的界面截图，用于集成验收。

use crate::Args;
use crate::bridge::{Bridge, FrameSet};
use crate::workbench::Selection;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use emergence_runtime::control::Op;
use emergence_runtime::core::AgentId;
use emergence_runtime::run::Change;
use std::path::PathBuf;

#[derive(clap::Args, Clone)]
pub struct ShotArgs {
    /// 推进到指定状态后保存一张截图并退出
    #[arg(long)]
    screenshot: Option<PathBuf>,
    /// 截图前推进的轮数
    #[arg(long, default_value_t = 3)]
    shot_rounds: u32,
    /// 截图前跳转到的历史轮次
    #[arg(long)]
    shot_seek: Option<u64>,
    #[arg(long, default_value_t = 0)]
    shot_agent: u32,
    /// 截图前创建关闭资格迹的分支，并让两个世界各再推进 shot-rounds 轮
    #[arg(long)]
    shot_fork: bool,
    /// 窗口逻辑尺寸
    #[arg(long, default_value = "1440x900", value_parser = parse_size)]
    pub size: (u32, u32),
    /// 截图使用的缩放系数
    #[arg(long, default_value_t = 1.0)]
    pub scale: f32,
}

impl ShotArgs {
    pub fn enabled(&self) -> bool {
        self.screenshot.is_some()
    }
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let (w, h) = text.split_once('x').ok_or("格式应为 宽x高")?;
    let parse = |s: &str| s.parse::<u32>().map_err(|e| e.to_string());
    let (w, h) = (parse(w)?, parse(h)?);
    if (640..=7680).contains(&w) && (480..=4320).contains(&h) {
        Ok((w, h))
    } else {
        Err("尺寸超出范围".into())
    }
}

pub struct ShotPlugin;

impl Plugin for ShotPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, drive.before(FrameSet::TakeView));
    }
}

/// 依次执行：单步 →（分支并推进）→ 跳转 → 等待检查结果与动画 → 截图。
fn drive(
    mut commands: Commands,
    args: Res<Args>,
    mut bridge: ResMut<Bridge>,
    mut selection: ResMut<Selection>,
    mut stage: Local<u32>,
    mut settled: Local<u32>,
) {
    let shot = &args.shot;
    let Some(path) = &shot.screenshot else { return };
    let rounds = u64::from(shot.shot_rounds);
    if let Some(e) = &bridge.current().error {
        eprintln!("错误：{e}");
        commands.write_message(AppExit::error());
        return;
    }
    let view = bridge.current().view.clone();
    match *stage {
        0 => {
            selection.choose(AgentId(shot.shot_agent));
            // 单条命令的推进量有上限
            for _ in 0..rounds / 1000 {
                bridge.control(Op::Step(1000));
            }
            bridge.control(Op::Step((rounds % 1000) as u32));
            *stage = 1;
        }
        1 if view.computed_round >= rounds => {
            if shot.shot_fork {
                let change = Change::NoTraces;
                bridge.current_mut().send(Op::Fork { round: view.computed_round, change });
            }
            *stage = 2;
        }
        2 if !shot.shot_fork => *stage = 4,
        2 if bridge.branch.is_some() => {
            for _ in 0..rounds.div_ceil(1000) {
                bridge.control(Op::Step(rounds.min(1000) as u32));
            }
            *stage = 3;
        }
        3 if view.computed_round >= 2 * rounds && bridge.main.view.computed_round >= 2 * rounds => {
            *stage = 4;
        }
        4 => {
            if let Some(round) = shot.shot_seek {
                bridge.current_mut().send(Op::Seek(Some(round)));
            }
            *stage = 5;
        }
        5 => {
            let ready = shot.shot_seek.is_none_or(|r| view.displayed_round == r)
                && bridge.current().inspected(view.displayed_round, selection.agent).is_some();
            *settled = if ready { *settled + 1 } else { 0 };
            // 等动画与面板布局稳定
            if *settled > 90 {
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(path.clone()))
                    .observe(|_: On<ScreenshotCaptured>, mut exit: MessageWriter<AppExit>| {
                        exit.write(AppExit::Success);
                    });
                *stage = 6;
            }
        }
        _ => {}
    }
}
