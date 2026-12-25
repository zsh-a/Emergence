//! 微缩小岛：让训练好的统一世界继续往下走，玩家可以动手改变麦田；也能播放一段记录。
//!
//! 会变化的东西都来自模拟结果；昼夜、海浪、草丛、地形起伏与衣着是装饰。

// Windows 发布版双击时不带命令行窗口
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod clue;
mod fields;
mod hand;
mod island;
mod land;
mod live;
mod panel;
mod people;
mod record;
mod shapes;
mod shot;
mod timeline;
mod trial;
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
#[command(name = "isle", version, about = "微缩小岛：看居民过日子，也可以动手改变麦田")]
struct Args {
    /// 只播放一段记录，不能动手；不给路径时播放内置的一段
    #[arg(long, num_args = 0..=1)]
    record: Option<Option<PathBuf>>,
    /// 不用内置的居民，按此种子重新训练一批，约需半分钟
    #[arg(long, conflicts_with = "record")]
    train: Option<u64>,
    /// 把训练好的居民存成文件后退出，用于更新内置的一份
    #[arg(long, requires = "train")]
    save: Option<PathBuf>,
    /// 直接打某一号荒年；同一号每次都相同
    #[arg(long, conflicts_with = "record")]
    famine: Option<u64>,
    /// 到某个时段自动动手，如 wither:3,12@130 或 sow:8,8@130；用于检查画面
    #[arg(long, conflicts_with = "record", value_parser = live::parse_plan)]
    act: Vec<live::Planned>,
    #[command(flatten)]
    shot: shot::ShotArgs,
}

/// 要展示的世界；只是存盘时返回空。
fn open(args: &Args) -> Result<Option<(Option<live::Live>, record::Record)>, String> {
    if let Some(path) = &args.record {
        let record = match path {
            Some(p) => record::Record::load(p).map_err(|e| format!("{}：{e}", p.display()))?,
            None => record::Record::parse(record::BUILT_IN)?,
        };
        return Ok(Some((None, record)));
    }
    let start = match args.train {
        Some(seed) => live::Start::train(seed)?,
        None => live::Start::built_in()?,
    };
    if let Some(path) = &args.save {
        start.save(path)?;
        println!("已保存到 {}", path.display());
        return Ok(None);
    }
    let until = args.shot.at.map_or(0, |t| t.ceil().clamp(0.0, 20_000.0) as usize);
    let chapter = args.famine.map_or(live::Chapter::Free, live::Chapter::Famine);
    let (live, record) = start.open(chapter, until, args.act.clone())?;
    Ok(Some((Some(live), record)))
}

fn main() -> ExitCode {
    let args = Args::parse();
    let (live, record) = match open(&args) {
        Ok(Some(world)) => world,
        Ok(None) => return ExitCode::SUCCESS,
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
    let mut app = App::new();
    if let Some(live) = live {
        app.insert_resource(live);
    }
    let exit = app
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
            hand::HandPlugin,
            ui::UiPlugin,
            shot::ShotPlugin,
        ))
        .run();
    match exit {
        AppExit::Success => ExitCode::SUCCESS,
        AppExit::Error(code) => ExitCode::from(code.get()),
    }
}
