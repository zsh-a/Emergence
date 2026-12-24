//! 与模拟线程的唯一接口：收发命令、每帧取一次视图、退出时释放线程。

use bevy::prelude::*;
use emergence_runtime::control::{Command, Op, Outcome, SessionHandle, Speed};
use emergence_runtime::core::AgentId;
use emergence_runtime::history::Inspection;
use emergence_runtime::run::RunSetup;
use emergence_runtime::view::WorldView;
use emergence_runtime::writer::Faults;
use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::JoinHandle;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Which {
    #[default]
    Main,
    Branch,
}

/// 一个会话以及界面对它的草稿状态。
pub struct Slot {
    handle: SessionHandle,
    /// 本帧所有面板共用的视图。
    pub view: Arc<WorldView>,
    /// 尚未被接受的命令，保持原编号重试。
    outbox: VecDeque<Command>,
    asked: Option<(u64, AgentId, u64)>,
    pub inspection: Option<Arc<Inspection>>,
    pub error: Option<String>,
    pub speed: Speed,
    /// 正在等待分支创建。
    pub forking: Option<u64>,
}

impl Slot {
    fn new(setup: RunSetup) -> emergence_runtime::Result<Self> {
        Ok(Self::adopt(SessionHandle::start(setup, Faults::default())?))
    }

    fn adopt(handle: SessionHandle) -> Self {
        Self {
            view: handle.view(),
            handle,
            outbox: VecDeque::new(),
            asked: None,
            inspection: None,
            error: None,
            speed: Speed::Rate(4.0),
            forking: None,
        }
    }

    pub fn unsent(&self) -> usize {
        self.outbox.len()
    }

    pub fn send(&mut self, op: Op) {
        self.error = None;
        if let Op::SetSpeed(s) = op {
            self.speed = s;
        }
        let command = self.handle.command(op);
        if matches!(command.op, Op::Fork { .. }) {
            self.forking = Some(command.id);
        }
        self.outbox.push_back(command);
    }

    /// 请求检查某次决策。同一目标只请求一次，结果按目标比对后才显示。
    pub fn inspect(&mut self, round: u64, agent: AgentId) {
        if self.asked.is_some_and(|(r, a, _)| (r, a) == (round, agent)) {
            return;
        }
        // 尚未发出的旧请求已无意义
        self.outbox.retain(|c| !matches!(c.op, Op::Inspect { .. }));
        let command = self.handle.command(Op::Inspect { round, agent });
        self.asked = Some((round, agent, command.id));
        self.outbox.push_back(command);
    }

    /// 与当前选择一致的检查结果。
    pub fn inspected(&self, round: u64, agent: AgentId) -> Option<&Arc<Inspection>> {
        self.inspection.as_ref().filter(|i| (i.round, i.agent) == (round, agent))
    }

    pub fn animated(&self) -> bool {
        matches!(self.speed, Speed::Rate(r) if r <= 8.0) || !self.view.running
    }

    fn poll(&mut self) -> Option<SessionHandle> {
        while let Some(command) = self.outbox.pop_front() {
            if let Err(command) = self.handle.submit(command) {
                self.outbox.push_front(command);
                break;
            }
        }
        let mut forked = None;
        while let Some(r) = self.handle.try_response() {
            if (&r.run_id, r.generation) != (&self.handle.run_id, self.handle.generation) {
                continue;
            }
            if self.forking == Some(r.command_id) {
                self.forking = None;
            }
            match r.outcome {
                Outcome::Done => {}
                Outcome::Rejected(e) => self.error = Some(e),
                Outcome::Inspected(i) => {
                    // 过时响应不得覆盖新选择
                    if self.asked.is_some_and(|(_, _, id)| id == r.command_id) {
                        self.inspection = Some(i);
                    }
                }
                Outcome::Forked(f) => forked = f.take(),
            }
        }
        if self.handle.finished() && self.error.is_none() {
            self.error = Some("模拟线程已结束".into());
        }
        self.view = self.handle.view();
        forked
    }
}

#[derive(Resource)]
pub struct Bridge {
    pub main: Slot,
    pub branch: Option<Slot>,
    pub active: Which,
    /// 控制命令是否同时发给父子两个世界。
    pub linked: bool,
    /// 正在后台排空日志的旧会话。
    closing: Vec<JoinHandle<()>>,
}

impl Bridge {
    pub fn new(setup: RunSetup) -> emergence_runtime::Result<Self> {
        Ok(Self {
            main: Slot::new(setup)?,
            branch: None,
            active: Which::Main,
            linked: true,
            closing: Vec::new(),
        })
    }

    pub fn current(&self) -> &Slot {
        match (self.active, &self.branch) {
            (Which::Branch, Some(b)) => b,
            _ => &self.main,
        }
    }

    pub fn current_mut(&mut self) -> &mut Slot {
        match (self.active, &mut self.branch) {
            (Which::Branch, Some(b)) => b,
            _ => &mut self.main,
        }
    }

    /// 推进类命令可同步给对照世界；其余命令只发给当前世界。
    pub fn control(&mut self, op: Op) {
        let shared = matches!(op, Op::Pause | Op::Resume | Op::Step(_) | Op::SetSpeed(_));
        if self.linked && shared && self.branch.is_some() {
            self.main.send(op.clone());
            if let Some(b) = &mut self.branch {
                b.send(op);
            }
        } else {
            self.current_mut().send(op);
        }
    }

    /// 载入另一个运行，取代当前全部会话。
    pub fn replace(&mut self, setup: RunSetup) -> emergence_runtime::Result<()> {
        let old = std::mem::replace(&mut self.main, Slot::new(setup)?);
        self.retire(old);
        if let Some(b) = self.branch.take() {
            self.retire(b);
        }
        self.active = Which::Main;
        Ok(())
    }

    /// 产生分支的世界成为父世界，新世界成为对照。
    fn install_branch(&mut self, handle: SessionHandle, from: Which) {
        let mut slot = Slot::adopt(handle);
        slot.send(Op::SetSpeed(self.current().speed));
        let old = self.branch.replace(slot);
        if let Some(old) = old {
            let old = match from {
                Which::Main => old,
                Which::Branch => std::mem::replace(&mut self.main, old),
            };
            self.retire(old);
        }
        self.active = Which::Branch;
    }

    fn retire(&mut self, slot: Slot) {
        self.closing.retain(|t| !t.is_finished());
        self.closing.push(std::thread::spawn(move || drop(slot)));
    }

    pub fn close_branch(&mut self) {
        if let Some(b) = self.branch.take() {
            self.retire(b);
        }
        self.active = Which::Main;
    }
}

impl Drop for Bridge {
    /// 退出前等待所有日志写完。
    fn drop(&mut self) {
        for t in self.closing.drain(..) {
            let _ = t.join();
        }
    }
}

pub struct SimulationBridgePlugin;

/// 每帧固定顺序：取视图 → 同步实体 → 更新动画。
#[derive(SystemSet, Clone, PartialEq, Eq, Hash, Debug)]
pub enum FrameSet {
    TakeView,
    SyncEntities,
    Animate,
}

impl Plugin for SimulationBridgePlugin {
    fn build(&self, app: &mut App) {
        app.configure_sets(
            Update,
            (FrameSet::TakeView, FrameSet::SyncEntities, FrameSet::Animate).chain(),
        )
        .add_systems(Update, take_views.in_set(FrameSet::TakeView))
        .add_systems(Last, shut_down);
    }
}

fn take_views(mut bridge: ResMut<Bridge>) {
    let bridge = &mut *bridge;
    let from_main = bridge.main.poll().map(|h| (h, Which::Main));
    let from_branch = bridge.branch.as_mut().and_then(Slot::poll).map(|h| (h, Which::Branch));
    for (handle, from) in from_main.into_iter().chain(from_branch) {
        bridge.install_branch(handle, from);
    }
}

/// 事件循环在部分平台上不会返回，收到退出消息时就释放线程并排空日志。
fn shut_down(mut exits: MessageReader<AppExit>, mut commands: Commands) {
    if exits.read().next().is_some() {
        commands.remove_resource::<Bridge>();
    }
}
