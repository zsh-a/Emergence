//! 载入历史、键盘跳转与恢复进度。

use crate::Args;
use crate::bridge::{Bridge, FrameSet};
use crate::workbench::Selection;
use bevy::prelude::*;
use bevy_egui::input::EguiWantsInput;
use emergence_runtime::control::Op;
use emergence_runtime::run::RunSetup;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};

type Loaded = emergence_runtime::Result<RunSetup>;

#[derive(Resource, Default)]
pub struct Library {
    pub runs: Vec<PathBuf>,
    pub open: bool,
    pub message: Option<String>,
    /// 恢复需要重演，放在后台线程进行。
    loading: Option<Mutex<Receiver<Loaded>>>,
}

impl Library {
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn refresh(&mut self, root: &Path) {
        let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
        self.runs =
            entries.map(|e| e.path()).filter(|p| p.join("manifest.toml").is_file()).collect();
        // 编号含创建时间，新的在前
        self.runs.sort();
        self.runs.reverse();
    }

    pub fn load(&mut self, path: PathBuf) {
        let (tx, rx) = channel();
        self.message = Some(format!("正在恢复 {}…", path.display()));
        self.loading = Some(Mutex::new(rx));
        std::thread::spawn(move || {
            let _ = tx.send(RunSetup::open(&path));
        });
    }
}

pub struct ReplayPlugin;

impl Plugin for ReplayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Library>()
            .add_systems(Startup, list_runs)
            .add_systems(Update, (finish_loading, shortcuts).chain().before(FrameSet::TakeView));
    }
}

fn list_runs(mut library: ResMut<Library>, args: Res<Args>) {
    library.refresh(&args.runs);
}

fn finish_loading(
    mut library: ResMut<Library>,
    mut bridge: ResMut<Bridge>,
    mut selection: ResMut<Selection>,
) {
    let Some(rx) = &library.loading else { return };
    let Ok(result) = rx.lock().expect("加载线程不持有锁").try_recv() else { return };
    library.loading = None;
    library.message = match result.and_then(|setup| bridge.replace(setup)) {
        Ok(()) => {
            library.open = false;
            selection.pinned = None;
            None
        }
        Err(e) => Some(format!("无法打开：{e}")),
    };
}

/// 空格暂停或继续，S 单步，左右方向键在历史中逐轮移动。编辑文本时全部屏蔽。
fn shortcuts(
    keys: Res<ButtonInput<KeyCode>>,
    egui: Res<EguiWantsInput>,
    mut bridge: ResMut<Bridge>,
) {
    if egui.wants_any_keyboard_input() {
        return;
    }
    let view = bridge.current().view.clone();
    if keys.just_pressed(KeyCode::Space) {
        bridge.control(if view.running { Op::Pause } else { Op::Resume });
    }
    if view.running {
        return;
    }
    if keys.just_pressed(KeyCode::KeyS) {
        bridge.control(Op::Step(1));
    }
    let at = view.displayed_round;
    if keys.just_pressed(KeyCode::ArrowLeft) && at > view.run.start_round + 1 {
        bridge.current_mut().send(Op::Seek(Some(at - 1)));
    }
    if keys.just_pressed(KeyCode::ArrowRight) && at < view.computed_round {
        bridge.current_mut().send(Op::Seek(Some(at + 1)));
    }
}
