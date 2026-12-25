//! 固定时刻的截图与帧时间测量，用于检查画面。

use crate::Args;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use std::path::PathBuf;

#[derive(clap::Args, Clone)]
pub struct ShotArgs {
    /// 停在指定时刻，保存一张截图并退出
    #[arg(long = "screenshot")]
    pub path: Option<PathBuf>,
    /// 从哪个时段开始，可带小数；默认从现在开始，播放记录时从头开始
    #[arg(long)]
    pub at: Option<f32>,
    /// 开始时选中的居民
    #[arg(long)]
    pub agent: Option<usize>,
    /// 镜头档位：0 全岛，1 一片，2 身边
    #[arg(long, default_value_t = 0)]
    pub level: usize,
    /// 不限帧率播放若干秒，打印帧时间并退出
    #[arg(long)]
    pub measure: Option<f32>,
    /// 窗口尺寸
    #[arg(long, default_value = "1440x900", value_parser = parse_size)]
    pub size: (u32, u32),
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let (w, h) = text.split_once('x').ok_or("格式应为 宽x高")?;
    let parse = |s: &str| s.parse::<u32>().map_err(|e| e.to_string());
    let (w, h) = (parse(w)?, parse(h)?);
    if (960..=7680).contains(&w) && (640..=4320).contains(&h) {
        Ok((w, h))
    } else {
        Err("尺寸超出范围".into())
    }
}

pub struct ShotPlugin;

impl Plugin for ShotPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (capture, measure));
    }
}

fn capture(mut commands: Commands, args: Res<Args>, time: Res<Time>, mut frames: Local<u32>) {
    let Some(path) = &args.shot.path else { return };
    // 等管线编译完成，镜头与物件停稳
    if time.elapsed_secs() < 3.0 || *frames > 120 {
        return;
    }
    *frames += 1;
    if *frames == 120 {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path.clone())).observe(
            |_: On<ScreenshotCaptured>, mut exit: MessageWriter<AppExit>| {
                exit.write(AppExit::Success);
            },
        );
        *frames += 1;
    }
}

fn measure(
    args: Res<Args>,
    time: Res<Time>,
    mut all: Local<Vec<f32>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(seconds) = args.shot.measure else { return };
    let past = time.elapsed_secs() - 3.0;
    if past < 0.0 {
        return;
    }
    if past < seconds {
        all.push(time.delta_secs() * 1000.0);
    } else if !all.is_empty() {
        all.sort_by(f32::total_cmp);
        let at = |q: f32| all[((all.len() - 1) as f32 * q) as usize];
        println!(
            "{} 帧，中位 {:.2} ms，99% {:.2} ms，最长 {:.2} ms",
            all.len(),
            at(0.5),
            at(0.99),
            at(1.0)
        );
        all.clear();
        exit.write(AppExit::Success);
    }
}
