//! 微缩小岛小样：播放一段统一世界的真实记录。这里没有规则，只有展示。
//!
//! 会变化的东西都来自记录；昼夜、海浪、草丛、地形起伏与衣着是装饰。

// Windows 发布版双击时不带命令行窗口
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod island;
mod land;
mod panel;
mod people;
mod record;
mod shapes;
mod shot;
mod ui;
mod view;

use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::{WgpuSettings, WgpuSettingsPriority};
use bevy::window::{PresentMode, WindowResizeConstraints, WindowResolution};
use bevy_egui::EguiPlugin;
use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Resource, Clone)]
#[command(name = "isle", version, about = "微缩小岛：播放一段真实记录")]
struct Args {
    /// 播放另一段记录，由 docs/design/isle/render/export 导出；默认播放内置的一段
    #[arg(long)]
    record: Option<PathBuf>,
    #[command(flatten)]
    shot: shot::ShotArgs,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let loaded = match &args.record {
        Some(path) => record::Record::load(path).map_err(|e| format!("{}：{e}", path.display())),
        None => record::Record::parse(record::BUILT_IN),
    };
    let record = match loaded {
        Ok(record) => record,
        Err(e) => {
            eprintln!("错误：{e}");
            return ExitCode::FAILURE;
        }
    };
    let (width, height) = args.shot.size;
    let window = Window {
        title: "Emergence · 微缩小岛".into(),
        resolution: WindowResolution::new(width, height),
        present_mode: if args.shot.measure.is_some() {
            PresentMode::AutoNoVsync
        } else {
            PresentMode::AutoVsync
        },
        resize_constraints: WindowResizeConstraints {
            min_width: 960.0,
            min_height: 640.0,
            ..default()
        },
        ..default()
    };
    // 与工作台相同：更高的特性档位在 WSL 的转接驱动上会丢失设备
    let mut wgpu = WgpuSettings::default();
    if std::env::var_os("WGPU_SETTINGS_PRIO").is_none() {
        wgpu.priority = WgpuSettingsPriority::WebGPU;
    }
    let exit = App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin { primary_window: Some(window), ..default() })
                .set(RenderPlugin { render_creation: wgpu.into(), ..default() })
                .set(LogPlugin { filter: "warn,wgpu=error,naga=error".into(), ..default() }),
        )
        .add_plugins(EguiPlugin::default())
        .insert_resource(people::Staging::new(&record))
        .insert_resource(record)
        .insert_resource(args)
        .add_plugins((
            view::ViewPlugin,
            island::IslandPlugin,
            people::PeoplePlugin,
            ui::UiPlugin,
            shot::ShotPlugin,
        ))
        .run();
    match exit {
        AppExit::Success => ExitCode::SUCCESS,
        AppExit::Error(code) => ExitCode::from(code.get()),
    }
}
