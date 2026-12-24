//! egui 工作台。绘制过程只读取本帧视图并登记动作，动作在下一次 Update 中各执行一次。

mod compare;
mod inspector;
mod plot;
mod timeline;
mod top;

use crate::Args;
use crate::bridge::{Bridge, FrameSet, Which};
use crate::replay::Library;
use crate::theme;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use emergence_runtime::chain::Chain;
use emergence_runtime::control::Op;
use emergence_runtime::core::AgentId;
use emergence_runtime::run::Change;
use std::path::PathBuf;

/// 当前选中的居民与固定展示的取得链。
#[derive(Resource)]
pub struct Selection {
    pub agent: AgentId,
    pub pinned: Option<Chain>,
    /// 是否显示居民本人看不到的信息。
    pub omniscient: bool,
}

impl Default for Selection {
    fn default() -> Self {
        Self { agent: AgentId(0), pinned: None, omniscient: false }
    }
}

impl Selection {
    pub fn choose(&mut self, agent: AgentId) {
        if self.pinned.as_ref().is_some_and(|c| c.agent != agent) {
            self.pinned = None;
        }
        self.agent = agent;
    }
}

/// 面板围出的中央区域（逻辑像素，左上为原点）。
#[derive(Resource)]
pub struct Stage {
    pub rect: Rect,
    /// 指针在中央区域内，且 egui 没有占用它。
    pub pointer_free: bool,
}

impl Default for Stage {
    fn default() -> Self {
        Self { rect: Rect::new(0.0, 0.0, 800.0, 600.0), pointer_free: false }
    }
}

/// 界面草稿：尚未提交的输入。
#[derive(Resource)]
struct Draft {
    seek: u64,
    change: Change,
    fork_round: Option<u64>,
}

pub enum Action {
    /// 推进类命令，可能同步给对照世界。
    Control(Op),
    /// 只发给当前世界。
    Current(Op),
    /// 选中居民并定位到某轮。
    Goto {
        round: u64,
        agent: AgentId,
    },
    Pin(Option<Chain>),
    Omniscient(bool),
    Link(bool),
    Switch(Which),
    CloseBranch,
    ToggleLibrary,
    Open(PathBuf),
}

#[derive(Resource, Default)]
struct Actions(Vec<Action>);

pub struct WorkbenchPlugin;

impl Plugin for WorkbenchPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Selection>()
            .init_resource::<Stage>()
            .init_resource::<Actions>()
            .insert_resource(Draft { seek: 1, change: Change::NoTraces, fork_round: None })
            .add_systems(Update, apply_actions.before(FrameSet::TakeView))
            .add_systems(Update, request_inspection.in_set(FrameSet::SyncEntities))
            .add_systems(EguiPrimaryContextPass, draw);
    }
}

fn apply_actions(
    mut actions: ResMut<Actions>,
    mut bridge: ResMut<Bridge>,
    mut selection: ResMut<Selection>,
    mut library: ResMut<Library>,
    args: Res<Args>,
) {
    for action in std::mem::take(&mut actions.0) {
        match action {
            Action::Control(op) => bridge.control(op),
            Action::Current(op) => bridge.current_mut().send(op),
            Action::Goto { round, agent } => {
                selection.choose(agent);
                let slot = bridge.current_mut();
                if !slot.view.running && slot.view.displayed_round != round {
                    slot.send(Op::Seek(Some(round)));
                }
            }
            Action::Pin(chain) => selection.pinned = chain,
            Action::Omniscient(on) => selection.omniscient = on,
            Action::Link(on) => bridge.linked = on,
            Action::Switch(which) => {
                bridge.active = which;
                selection.pinned = None;
            }
            Action::CloseBranch => {
                bridge.close_branch();
                selection.pinned = None;
            }
            Action::ToggleLibrary => {
                library.open = !library.open;
                library.refresh(&args.runs);
            }
            Action::Open(path) => library.load(path),
        }
    }
}

/// 暂停或慢速播放时，自动检查当前画面对应的决策。
fn request_inspection(mut bridge: ResMut<Bridge>, selection: Res<Selection>) {
    let slot = bridge.current_mut();
    let round = slot.view.displayed_round;
    if slot.animated() && round > slot.view.run.start_round {
        slot.inspect(round, selection.agent);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut contexts: EguiContexts,
    bridge: Res<Bridge>,
    selection: Res<Selection>,
    library: Res<Library>,
    mut stage: ResMut<Stage>,
    mut draft: ResMut<Draft>,
    mut actions: ResMut<Actions>,
    mut styled: Local<bool>,
) -> Result {
    let ctx = contexts.ctx_mut()?.clone();
    if !*styled {
        theme::install(&ctx);
        *styled = true;
        // 新字体从下一帧起可用
        return Ok(());
    }
    // 同一帧可能重复布局，只保留最后一次登记的动作
    let mut out = Vec::new();
    let mut root = egui::Ui::new(
        ctx.clone(),
        "workbench".into(),
        egui::UiBuilder::new().layer_id(egui::LayerId::background()).max_rect(ctx.viewport_rect()),
    );
    egui::Panel::top("top").show(&mut root, |ui| top::show(ui, &bridge, &mut draft, &mut out));
    egui::Panel::bottom("timeline")
        .exact_size(228.0)
        .show(&mut root, |ui| timeline::show(ui, bridge.current(), &selection, &mut out));
    egui::Panel::left("compare").default_size(300.0).size_range(260.0..=420.0).show(
        &mut root,
        |ui| {
            egui::ScrollArea::vertical()
                .show(ui, |ui| compare::show(ui, &bridge, &selection, &mut draft, &mut out));
        },
    );
    egui::Panel::right("inspector").default_size(370.0).size_range(330.0..=520.0).show(
        &mut root,
        |ui| {
            egui::ScrollArea::vertical()
                .show(ui, |ui| inspector::show(ui, bridge.current(), &selection, &mut out));
        },
    );
    if library.open {
        library_window(&ctx, &library, &mut out);
    }

    let free = root.available_rect_before_wrap();
    // 顶部留给图例，节点不与文字重叠
    stage.rect = Rect::new(free.min.x, free.min.y + 48.0, free.max.x, free.max.y);
    let pointer = ctx.pointer_latest_pos();
    let on_background = |p| ctx.layer_id_at(p).is_none_or(|l| l.order == egui::Order::Background);
    stage.pointer_free = ctx.dragged_id().is_none()
        && pointer.is_some_and(|p| free.shrink(4.0).contains(p) && on_background(p));
    legend(&root, free);
    actions.0 = out;
    Ok(())
}

/// 中央区域左上角的图例。
fn legend(ui: &egui::Ui, free: egui::Rect) {
    let painter = &ui.painter().with_clip_rect(free);
    let font = egui::FontId::proportional(12.0);
    let origin = free.min + egui::vec2(14.0, 16.0);
    for kind in 0..4u8 {
        let at = origin + egui::vec2(f32::from(kind) * 78.0, 0.0);
        theme::paint_kind(painter, at, 7.0, kind);
        let label = format!("G{kind} {}", theme::shape_name(kind));
        painter.text(
            at + egui::vec2(12.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            font.clone(),
            theme::DIM,
        );
    }
    painter.text(
        origin + egui::vec2(-6.0, 20.0),
        egui::Align2::LEFT_CENTER,
        "中心：持有品　缺口：目标品　绿线：成交　红线：拒绝　灰线：同类",
        font.clone(),
        theme::DIM,
    );
    painter.text(
        origin + egui::vec2(-6.0, 38.0),
        egui::Align2::LEFT_CENTER,
        "环形位置不代表距离",
        font,
        theme::DIM,
    );
}

fn library_window(ctx: &egui::Context, library: &Library, out: &mut Vec<Action>) {
    egui::Window::new("打开历史运行").collapsible(false).show(ctx, |ui| {
        if let Some(message) = &library.message {
            ui.colored_label(theme::WARN, message);
        }
        if library.runs.is_empty() {
            ui.label("没有找到运行记录");
        }
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for path in &library.runs {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if ui.add_enabled(!library.loading(), egui::Button::new(name)).clicked() {
                    out.push(Action::Open(path.clone()));
                }
            }
        });
        ui.separator();
        if ui.button("关闭").clicked() {
            out.push(Action::ToggleLibrary);
        }
    });
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(text).size(15.0).strong().color(theme::ACCENT));
}

fn dim(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(egui::RichText::new(text).size(12.0).color(theme::DIM));
}
