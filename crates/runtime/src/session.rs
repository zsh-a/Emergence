//! 交互模拟线程。独占一个实验的经济状态、学习状态与随机流。

use crate::control::{Command, Forked, Op, Outcome, Response, SessionHandle, Speed};
use crate::error::RuntimeError;
use crate::history::History;
use crate::metrics::Tally;
use crate::recorder::Recorder;
use crate::run::{Change, RunSetup};
use crate::view::{CURVE_WINDOW, CurvePoint, Phase, RunInfo, WorldView, curve};
use crate::writer::{Faults, LogWriter};
use arc_swap::ArcSwap;
use crossbeam_channel::{Receiver, Sender, TryRecvError, never};
use emergence_core::ScenarioKind;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(16);
const STATS: Duration = Duration::from_millis(500);
/// 单条命令内推进的上限，保证暂停能及时响应。
const MAX_STEP: u32 = 1000;
/// 时间线展示的轮数。
const TIMELINE: u64 = 24;
/// 重复命令去重的记忆长度。
const REMEMBERED: usize = 256;

pub(crate) struct Session {
    info: Arc<RunInfo>,
    generation: u64,
    root: PathBuf,
    config: Arc<crate::Config>,
    recorder: Recorder,
    history: History,
    tallies: Vec<Tally>,
    curve: Arc<Vec<CurvePoint>>,
    phase: Phase,
    epsilon: f64,
    running: bool,
    speed: Speed,
    due: Instant,
    seek: Option<u64>,
    notice: Option<String>,
    read_only: Option<String>,
    view: Arc<ArcSwap<WorldView>>,
    published: Instant,
    stats_at: Instant,
    reply: Sender<Response>,
    backlog: VecDeque<Response>,
    answered: VecDeque<Response>,
}

impl Session {
    pub(crate) fn run_id(&self) -> &str {
        &self.info.run_id
    }

    pub(crate) fn shared_view(&self) -> Arc<ArcSwap<WorldView>> {
        self.view.clone()
    }

    pub(crate) fn new(
        setup: RunSetup,
        faults: Faults,
        generation: u64,
        reply: Sender<Response>,
    ) -> Result<Self, RuntimeError> {
        let manifest = &setup.dir.manifest;
        let state = setup.sim.snapshot()?;
        let info = Arc::new(RunInfo {
            run_id: manifest.run_id.clone(),
            branch: manifest.branch.clone(),
            scenario: match setup.config.world.scenario {
                ScenarioKind::Cycle => "四组循环需求",
                ScenarioKind::Direct => "两组直接互补",
            }
            .into(),
            seed: manifest.seeds.matching,
            path: setup.dir.path.display().to_string(),
            agents: setup.sim.world().agents().to_vec(),
            start_round: manifest.start_round,
            training_rounds: setup.config.experiment.training_rounds,
            scripted_rounds: state.script.len() as u64,
        });
        let mode = state.mode;
        let round = setup.sim.round();
        let epsilon = mode.epsilon.unwrap_or_else(|| setup.config.epsilon(round.max(1)));
        let writer = LogWriter::spawn(setup.dir.clone(), setup.segments, faults);
        let history = History::new(
            setup.config.clone(),
            setup.dir.path.clone(),
            writer.shared().clone(),
            setup.checkpoints,
            info.start_round,
        );
        let interval = setup.config.experiment.snapshot_interval_interactive;
        let now = Instant::now();
        let root = setup.dir.path.parent().map_or_else(|| PathBuf::from("."), PathBuf::from);
        let notice = (!setup.warnings.is_empty()).then(|| setup.warnings.join("；"));
        let phase = if mode.learning { Phase::Training } else { Phase::Evaluation };
        let placeholder = Arc::new(ArcSwap::from_pointee(WorldView {
            run: info.clone(),
            generation,
            phase,
            running: false,
            epsilon,
            computed_round: round,
            durable_round: writer.shared().durable_round(),
            displayed_round: round,
            historical: false,
            record: None,
            held: Arc::new(setup.sim.world().held().to_vec()),
            recent: Arc::default(),
            curve: Arc::default(),
            storage_error: None,
            notice: notice.clone(),
            read_only: setup.read_only.clone(),
        }));
        let mut session = Self {
            info,
            generation,
            root,
            config: setup.config,
            recorder: Recorder::new(setup.sim, writer, interval),
            history,
            tallies: setup.tallies,
            curve: Arc::default(),
            phase,
            epsilon,
            running: false,
            speed: Speed::Rate(4.0),
            due: now,
            seek: None,
            notice,
            read_only: setup.read_only,
            view: placeholder,
            published: now,
            stats_at: now,
            reply,
            backlog: VecDeque::new(),
            answered: VecDeque::new(),
        };
        session.publish(true);
        Ok(session)
    }

    pub(crate) fn run(mut self, control: &Receiver<Command>, urgent: &Receiver<Command>) {
        let stop = loop {
            self.send_backlog();
            // 高优先级通道每轮都先检查
            match urgent.try_recv() {
                Ok(c) => match self.handle(c) {
                    Some(stop) => break Some(stop),
                    None => continue,
                },
                Err(TryRecvError::Disconnected) => break None,
                Err(TryRecvError::Empty) => {}
            }
            // 回复积压时不再接收普通命令，由队列向界面施加反压
            if self.backlog.is_empty()
                && let Ok(c) = control.try_recv()
            {
                if let Some(stop) = self.handle(c) {
                    break Some(stop);
                }
                continue;
            }
            let ready = self.recorder.ready();
            self.check_storage();
            if self.running && ready && Instant::now() >= self.due {
                self.advance();
                continue;
            }
            self.idle(control, urgent, ready);
        };
        self.finish(stop);
    }

    /// 等到下一次到期、命令到达或需要刷新落盘进度。
    fn idle(&mut self, control: &Receiver<Command>, urgent: &Receiver<Command>, ready: bool) {
        let wait = match (self.running && ready, ready) {
            (true, _) => self.due.saturating_duration_since(Instant::now()),
            (_, false) => Duration::from_millis(2),
            _ => Duration::from_millis(50),
        };
        let none = never();
        let control = if self.backlog.is_empty() { control } else { &none };
        // 只等待就绪，由主循环按优先级取出
        let mut select = crossbeam_channel::Select::new();
        select.recv(control);
        select.recv(urgent);
        let _ = select.ready_timeout(wait.min(Duration::from_millis(50)));
        let shown = self.view.load().durable_round;
        if shown != self.recorder.writer().shared().durable_round() {
            self.publish(false);
        }
    }

    fn check_storage(&mut self) {
        let error = self.recorder.writer().shared().error();
        if error.is_some() && self.running {
            self.running = false;
            self.notice = Some("日志写入失败，模拟已暂停".into());
        }
        if self.view.load().storage_error != error {
            self.publish(true);
        }
    }

    fn advance(&mut self) {
        let now = Instant::now();
        self.due = match self.speed {
            Speed::Max => now,
            // 落后过多时不追赶，避免恢复后突然爆发
            Speed::Rate(r) => {
                let period = Duration::from_secs_f32(1.0 / r.max(0.1));
                (self.due + period).max(now.checked_sub(period).unwrap_or(now))
            }
        };
        if let Err(e) = self.step_once() {
            self.running = false;
            self.read_only = Some(e.to_string());
            self.publish(true);
            return;
        }
        let round = self.recorder.sim.round();
        if self.phase == Phase::Training && round == self.info.training_rounds {
            self.pause();
            self.notice = Some(format!("已完成设定的 {round} 轮训练，可继续或从此处分支"));
            self.publish(true);
        } else if now.duration_since(self.published) >= FRAME {
            self.publish(false);
        }
    }

    fn step_once(&mut self) -> Result<(), RuntimeError> {
        let (record, checkpoint) = self.recorder.step()?;
        self.epsilon = record.epsilon;
        self.tallies.push(Tally::of(&record));
        self.history.push(record);
        if let Some(snapshot) = checkpoint {
            self.history.add_checkpoint(snapshot);
        }
        Ok(())
    }

    fn pause(&mut self) {
        self.running = false;
        self.recorder.flush();
        self.recorder.ready();
    }

    /// 返回 `Some` 表示应当停止。
    fn handle(&mut self, command: Command) -> Option<Command> {
        if let Some(earlier) = self.answered.iter().find(|r| r.command_id == command.id) {
            self.backlog.push_back(earlier.clone());
            return None;
        }
        if command.run_id != self.info.run_id || command.generation != self.generation {
            self.answer(command.id, Outcome::Rejected("命令属于其他运行或旧代次".into()));
            return None;
        }
        if command.op == Op::Stop {
            return Some(command);
        }
        let outcome = self.apply(&command.op).unwrap_or_else(Outcome::Rejected);
        // 先发布视图，再确认命令：收到确认时画面已经就绪
        if !matches!(command.op, Op::Inspect { .. }) {
            self.publish(true);
        }
        self.answer(command.id, outcome);
        None
    }

    fn apply(&mut self, op: &Op) -> Result<Outcome, String> {
        let text = |e: RuntimeError| e.to_string();
        match op {
            Op::Pause => self.pause(),
            Op::Resume => {
                self.can_advance()?;
                self.seek = None;
                self.notice = None;
                self.running = true;
                self.due = Instant::now();
            }
            Op::Step(n) => {
                if self.running {
                    return Err("运行中不能单步，请先暂停".into());
                }
                if *n > MAX_STEP {
                    return Err(format!("一次最多单步 {MAX_STEP} 轮，更多请用继续"));
                }
                self.can_advance()?;
                self.seek = None;
                self.notice = None;
                for _ in 0..*n {
                    // 等待写线程腾出队列，出错则停在已完成的轮次
                    while !self.recorder.ready() {
                        self.can_advance()?;
                        std::thread::sleep(Duration::from_micros(200));
                    }
                    self.step_once().map_err(text)?;
                }
            }
            Op::SetSpeed(speed) => {
                if matches!(speed, Speed::Rate(r) if !r.is_finite() || *r <= 0.0) {
                    return Err("速度须为正数".into());
                }
                self.speed = *speed;
                self.due = Instant::now();
            }
            Op::Inspect { round, agent } => {
                let found = self.history.inspect(*round, *agent).map_err(text)?;
                return Ok(Outcome::Inspected(Arc::new(found)));
            }
            Op::Seek(target) => {
                if self.running {
                    return Err("运行中不能跳转，请先暂停".into());
                }
                if let Some(round) = target {
                    let missing = || format!("第 {round} 轮不在本运行的记录范围内");
                    self.history.get(*round).map_err(text)?.ok_or_else(missing)?;
                }
                self.seek = target.filter(|&r| r != self.recorder.sim.round());
            }
            Op::Fork { round, change } => return self.fork(*round, change).map_err(text),
            Op::RetryStorage => self.recorder.writer().retry(),
            Op::Stop => unreachable!("handle 已处理"),
        }
        Ok(Outcome::Done)
    }

    fn can_advance(&self) -> Result<(), String> {
        if let Some(reason) = &self.read_only {
            return Err(reason.clone());
        }
        match self.recorder.writer().shared().error() {
            Some(e) => Err(format!("日志写入失败：{e}。请先重试写入")),
            None => Ok(()),
        }
    }

    fn fork(&mut self, round: u64, change: &Change) -> Result<Outcome, RuntimeError> {
        let state = self.history.state_at(round)?.snapshot()?;
        let tallies = self.tallies[..round as usize].to_vec();
        let id = &self.info.run_id;
        let setup = RunSetup::fork(&self.config, id, state, change, &self.root, tallies)?;
        let handle = SessionHandle::start(setup, Faults::default())?;
        Ok(Outcome::Forked(Forked::new(handle)))
    }

    fn answer(&mut self, command_id: u64, outcome: Outcome) {
        let response = Response {
            command_id,
            run_id: self.info.run_id.clone(),
            generation: self.generation,
            applied_round: self.recorder.sim.round(),
            outcome,
        };
        if self.answered.len() >= REMEMBERED {
            self.answered.pop_front();
        }
        self.answered.push_back(response.clone());
        self.backlog.push_back(response);
        self.send_backlog();
    }

    fn send_backlog(&mut self) {
        while let Some(response) = self.backlog.pop_front() {
            if let Err(e) = self.reply.try_send(response) {
                if e.is_full() {
                    self.backlog.push_front(e.into_inner());
                }
                break;
            }
        }
    }

    /// `immediate` 用于暂停、单步和命令确认：统计同时刷新。
    fn publish(&mut self, immediate: bool) {
        let now = Instant::now();
        let complete = self.tallies.len() as u64 / CURVE_WINDOW;
        if (immediate || now.duration_since(self.stats_at) >= STATS)
            && complete != self.curve.len() as u64
        {
            self.curve = Arc::new(curve(&self.tallies));
            self.stats_at = now;
        }
        let computed = self.recorder.sim.round();
        let displayed = self.seek.unwrap_or(computed);
        let first = displayed.saturating_sub(TIMELINE - 1);
        let mut recent = Vec::new();
        for round in first..=displayed {
            match self.history.get(round) {
                Ok(Some(record)) => recent.push(record),
                Ok(None) => {}
                Err(e) => self.notice = Some(e.to_string()),
            }
        }
        let record = recent.last().filter(|r| r.round == displayed).cloned();
        let held = match &record {
            Some(r) => r.held_after.clone(),
            None => self.recorder.sim.world().held().to_vec(),
        };
        let shared = self.recorder.writer().shared();
        self.view.store(Arc::new(WorldView {
            run: self.info.clone(),
            generation: self.generation,
            phase: self.phase,
            running: self.running,
            epsilon: record.as_ref().map_or(self.epsilon, |r| r.epsilon),
            computed_round: computed,
            durable_round: shared.durable_round(),
            displayed_round: displayed,
            historical: self.seek.is_some(),
            record,
            held: Arc::new(held),
            recent: Arc::new(recent),
            curve: self.curve.clone(),
            storage_error: shared.error(),
            notice: self.notice.clone(),
            read_only: self.read_only.clone(),
        }));
        self.published = now;
    }

    fn finish(self, stop: Option<Command>) {
        let Self { recorder, reply, info, generation, view, .. } = self;
        let (sim, result) = recorder.finish();
        let round = sim.round();
        let mut last = WorldView::clone(&view.load());
        last.running = false;
        let outcome = match result {
            Ok(durable) => {
                last.durable_round = durable;
                Outcome::Done
            }
            Err(e) => {
                last.storage_error = Some(e.clone());
                Outcome::Rejected(format!("日志未能全部写入：{e}"))
            }
        };
        view.store(Arc::new(last));
        if let Some(c) = stop {
            let _ = reply.try_send(Response {
                command_id: c.id,
                run_id: info.run_id.clone(),
                generation,
                applied_round: round,
                outcome,
            });
        }
    }
}
