//! 桌面端：Bevy 场景 + egui 工作台。经济规则全部在运行时内，这里只展示与发命令。

mod bridge;
mod replay;
mod scene;
mod shot;
mod theme;
mod workbench;

use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::{WgpuSettings, WgpuSettingsPriority};
use bevy::window::{ExitCondition, WindowResizeConstraints, WindowResolution};
use bevy_egui::EguiPlugin;
use clap::Parser;
use emergence_runtime::config::Config;
use emergence_runtime::run::RunSetup;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Resource, Clone)]
#[command(name = "emergence-viewer", version, about = "Emergence E01 桌面工作台")]
pub struct Args {
    /// 与 CLI 共用的实验配置
    #[arg(long, default_value = "config/e01.toml")]
    config: PathBuf,
    #[arg(long, default_value_t = 0)]
    seed: u64,
    /// 运行目录的根
    #[arg(long, default_value = "runs")]
    runs: PathBuf,
    /// 打开已有运行，而不是新建
    #[arg(long)]
    open: Option<PathBuf>,
    /// 前三轮使用第 3.2 节的手工轨迹
    #[arg(long)]
    fixture: bool,
    #[command(flatten)]
    shot: shot::ShotArgs,
}

/// 只用标准 2D 图元，因此按 WebGPU 基线申请设备。
/// 更高的特性档位在 WSL 的 D3D12 转接驱动上会丢失设备。
fn rendering() -> WgpuSettings {
    let mut settings = WgpuSettings::default();
    if std::env::var_os("WGPU_SETTINGS_PRIO").is_none() {
        settings.priority = WgpuSettingsPriority::WebGPU;
    }
    settings
}

fn main() -> ExitCode {
    let args = Args::parse();
    let setup = match &args.open {
        Some(path) => RunSetup::open(path),
        None => Config::load(&args.config)
            .and_then(|c| RunSetup::create(&c, args.seed, &args.runs, args.fixture)),
    };
    let bridge = match setup.and_then(bridge::Bridge::new) {
        Ok(bridge) => bridge,
        Err(e) => {
            eprintln!("错误：{e}");
            return ExitCode::FAILURE;
        }
    };
    let (width, height) = args.shot.size;
    let mut resolution = WindowResolution::new(width, height);
    if args.shot.enabled() {
        // 参数是逻辑尺寸，物理像素随缩放增加
        let physical = |v: u32| (v as f32 * args.shot.scale) as u32;
        resolution = WindowResolution::new(physical(width), physical(height));
        resolution = resolution.with_scale_factor_override(args.shot.scale);
    }
    let window = Window {
        title: "Emergence · E01 间接交换".into(),
        resolution,
        resize_constraints: WindowResizeConstraints {
            min_width: 1100.0,
            min_height: 720.0,
            ..default()
        },
        ..default()
    };
    let exit = App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(window),
                    exit_condition: ExitCondition::OnPrimaryClosed,
                    ..default()
                })
                .set(RenderPlugin { render_creation: rendering().into(), ..default() })
                .set(LogPlugin { filter: "warn,wgpu=error,naga=error".into(), ..default() }),
        )
        .add_plugins(EguiPlugin::default())
        .insert_resource(ClearColor(theme::BACKGROUND))
        .insert_resource(bridge)
        .insert_resource(args)
        .add_plugins((
            bridge::SimulationBridgePlugin,
            scene::WorldViewPlugin,
            workbench::WorkbenchPlugin,
            replay::ReplayPlugin,
            shot::ShotPlugin,
        ))
        .run();
    match exit {
        AppExit::Success => ExitCode::SUCCESS,
        AppExit::Error(code) => ExitCode::from(code.get()),
    }
}
