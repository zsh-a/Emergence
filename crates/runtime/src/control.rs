//! 会话控制协议与句柄。界面只通过这里与模拟线程交互。

use crate::error::RuntimeError;
use crate::history::Inspection;
use crate::run::{Change, RunSetup};
use crate::session::Session;
use crate::view::WorldView;
use crate::writer::Faults;
use arc_swap::ArcSwap;
use crossbeam_channel::{Receiver, Sender, bounded};
use emergence_core::AgentId;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const CONTROL_QUEUE: usize = 32;

static GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speed {
    /// 每秒轮数。
    Rate(f32),
    Max,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Pause,
    Resume,
    Step(u32),
    SetSpeed(Speed),
    Inspect {
        round: u64,
        agent: AgentId,
    },
    /// `None` 返回最新一轮。
    Seek(Option<u64>),
    Fork {
        round: u64,
        change: Change,
    },
    RetryStorage,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub id: u64,
    pub run_id: String,
    pub generation: u64,
    pub op: Op,
}

/// 新分支的会话句柄，只能取走一次。
#[derive(Clone)]
pub struct Forked(Arc<Mutex<Option<SessionHandle>>>);

impl Forked {
    pub(crate) fn new(handle: SessionHandle) -> Self {
        Self(Arc::new(Mutex::new(Some(handle))))
    }

    pub fn take(&self) -> Option<SessionHandle> {
        self.0.lock().ok()?.take()
    }
}

#[derive(Clone)]
pub enum Outcome {
    Done,
    Rejected(String),
    Inspected(Arc<Inspection>),
    Forked(Forked),
}

#[derive(Clone)]
pub struct Response {
    pub command_id: u64,
    pub run_id: String,
    pub generation: u64,
    pub applied_round: u64,
    pub outcome: Outcome,
}

pub struct SessionHandle {
    pub run_id: String,
    pub generation: u64,
    next_id: u64,
    channels: Option<(Sender<Command>, Sender<Command>)>,
    responses: Receiver<Response>,
    view: Arc<ArcSwap<WorldView>>,
    thread: Option<JoinHandle<()>>,
}

impl SessionHandle {
    pub fn start(setup: RunSetup, faults: Faults) -> Result<Self, RuntimeError> {
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        let (control, control_rx) = bounded(CONTROL_QUEUE);
        let (urgent, urgent_rx) = bounded(CONTROL_QUEUE);
        let (reply, responses) = bounded(CONTROL_QUEUE);
        let session = Session::new(setup, faults, generation, reply)?;
        let (run_id, view) = (session.run_id().to_owned(), session.shared_view());
        let thread = std::thread::Builder::new()
            .name("emergence-sim".into())
            .spawn(move || session.run(&control_rx, &urgent_rx))
            .map_err(|source| RuntimeError::Io { context: "创建模拟线程".into(), source })?;
        Ok(Self {
            run_id,
            generation,
            next_id: 1,
            channels: Some((control, urgent)),
            responses,
            view,
            thread: Some(thread),
        })
    }

    pub fn view(&self) -> Arc<WorldView> {
        self.view.load_full()
    }

    pub fn command(&mut self, op: Op) -> Command {
        let id = self.next_id;
        self.next_id += 1;
        Command { id, run_id: self.run_id.clone(), generation: self.generation, op }
    }

    /// 队列已满或会话已结束时退回原命令，调用方可用同一编号重试。
    pub fn submit(&self, command: Command) -> Result<(), Command> {
        let Some((control, urgent)) = &self.channels else { return Err(command) };
        let channel = if matches!(command.op, Op::Pause | Op::Stop) { urgent } else { control };
        channel.try_send(command).map_err(|e| e.into_inner())
    }

    pub fn try_response(&self) -> Option<Response> {
        self.responses.try_recv().ok()
    }

    pub fn wait_response(&self, timeout: Duration) -> Option<Response> {
        self.responses.recv_timeout(timeout).ok()
    }

    pub fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for SessionHandle {
    /// 断开控制通道即请求停止，等待日志排空后返回。
    fn drop(&mut self) {
        self.channels = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
