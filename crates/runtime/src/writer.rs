//! 日志写线程。有界队列在写入变慢时限制模拟推进，失败时保留原任务等待重试。

use crate::error::Result;
use crate::sim::{RoundRecord, SimSnapshot};
use crate::storage::{RunDir, Segment};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const QUEUE: usize = 4;

pub enum Job {
    Segment(Vec<Arc<RoundRecord>>),
    Checkpoint(Arc<SimSnapshot>),
}

/// 验收测试用的故障注入。正常运行保持默认值。
#[derive(Clone, Default)]
pub struct Faults {
    pub delay: Duration,
    /// 大于零时，接下来的若干次写入直接失败。
    pub failures: Arc<AtomicU64>,
}

pub struct Shared {
    durable: AtomicU64,
    error: Mutex<Option<String>>,
    segments: Mutex<Vec<Segment>>,
}

impl Shared {
    /// 已落盘并提交索引的最后一轮。
    pub fn durable_round(&self) -> u64 {
        self.durable.load(Ordering::Acquire)
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().expect("写线程未 panic").clone()
    }

    pub fn segment_for(&self, round: u64) -> Option<Segment> {
        let segments = self.segments.lock().expect("写线程未 panic");
        let i = segments.partition_point(|s| s.range.last_round < round);
        segments.get(i).filter(|s| s.range.first_round <= round).cloned()
    }
}

pub struct LogWriter {
    jobs: Option<Sender<Job>>,
    retry: Sender<()>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl LogWriter {
    pub fn spawn(dir: Arc<RunDir>, segments: Vec<Segment>, faults: Faults) -> Self {
        let durable = segments.last().map_or(dir.manifest.start_round, |s| s.range.last_round);
        let shared = Arc::new(Shared {
            durable: AtomicU64::new(durable),
            error: Mutex::new(None),
            segments: Mutex::new(segments),
        });
        let (jobs, rx) = bounded(QUEUE);
        let (retry, retry_rx) = bounded(1);
        let thread = std::thread::Builder::new()
            .name("emergence-log".into())
            .spawn({
                let shared = shared.clone();
                move || run(&dir, &rx, &retry_rx, &shared, &faults)
            })
            .expect("创建日志线程");
        Self { jobs: Some(jobs), retry, shared, thread: Some(thread) }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// 队列满时原样退回任务，由调用方暂停推进后重试。
    pub fn try_push(&self, job: Job) -> std::result::Result<(), Job> {
        match self.jobs.as_ref().expect("关闭后不再写入").try_send(job) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(job) | TrySendError::Disconnected(job)) => Err(job),
        }
    }

    pub fn retry(&self) {
        let _ = self.retry.try_send(());
    }

    /// 排空队列。若仍有未解决的写入错误，返回该错误；磁盘停留在最后可恢复位置。
    pub fn close(mut self) -> Result<u64, String> {
        self.shutdown();
        match self.shared.error() {
            Some(e) => Err(e),
            None => Ok(self.shared.durable_round()),
        }
    }

    fn shutdown(&mut self) {
        self.jobs = None;
        // 写线程若停在错误上，断开重试通道会让它放弃并退出
        self.retry = bounded(0).0;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for LogWriter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(dir: &RunDir, jobs: &Receiver<Job>, retry: &Receiver<()>, shared: &Shared, faults: &Faults) {
    for job in jobs {
        while let Err(e) = write(dir, &job, shared, faults) {
            tracing::error!("日志写入失败：{e}");
            // 清掉出错之前积压的重试信号
            let _ = retry.try_recv();
            *shared.error.lock().expect("会话线程未 panic") = Some(e.to_string());
            if retry.recv().is_err() {
                return;
            }
            *shared.error.lock().expect("会话线程未 panic") = None;
        }
    }
}

fn write(dir: &RunDir, job: &Job, shared: &Shared, faults: &Faults) -> Result<()> {
    if !faults.delay.is_zero() {
        std::thread::sleep(faults.delay);
    }
    let take = |n: u64| n.checked_sub(1);
    if faults.failures.try_update(Ordering::AcqRel, Ordering::Acquire, take).is_ok() {
        return Err(crate::RuntimeError::Unavailable("注入的写入故障".into()));
    }
    match job {
        Job::Checkpoint(s) => dir.save_checkpoint(s),
        Job::Segment(records) => {
            let segment = dir.append(records)?;
            let last = segment.range.last_round;
            shared.segments.lock().expect("会话线程未 panic").push(segment);
            shared.durable.store(last, Ordering::Release);
            Ok(())
        }
    }
}
