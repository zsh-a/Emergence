//! 把推进与落盘连在一起。CLI 与交互会话共用同一条记录路径。

use crate::error::{Result, RuntimeError};
use crate::sim::{RoundRecord, SimSnapshot, Simulation};
use crate::writer::{Job, LogWriter};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

pub struct Recorder {
    pub sim: Simulation,
    writer: LogWriter,
    buffer: Vec<Arc<RoundRecord>>,
    /// 队列已满时暂存，未清空前不得继续推进。
    held: VecDeque<Job>,
    interval: u64,
}

impl Recorder {
    pub fn new(sim: Simulation, writer: LogWriter, interval: u64) -> Self {
        Self { sim, writer, buffer: Vec::new(), held: VecDeque::new(), interval }
    }

    pub fn writer(&self) -> &LogWriter {
        &self.writer
    }

    /// 尝试把暂存任务交给写线程。返回是否可以继续推进。
    pub fn ready(&mut self) -> bool {
        while let Some(job) = self.held.pop_front() {
            if let Err(job) = self.writer.try_push(job) {
                self.held.push_front(job);
                return false;
            }
        }
        self.writer.shared().error().is_none()
    }

    /// 推进一轮。到达快照间隔时返回检查点。调用前须 `ready()`。
    pub fn step(&mut self) -> Result<(Arc<RoundRecord>, Option<Arc<SimSnapshot>>)> {
        debug_assert!(self.held.is_empty(), "队列未清空时不得推进");
        let record = Arc::new(self.sim.step()?);
        self.buffer.push(record.clone());
        let mut checkpoint = None;
        if record.round.is_multiple_of(self.interval) {
            let snapshot = Arc::new(self.sim.snapshot()?);
            self.flush();
            self.held.push_back(Job::Checkpoint(snapshot.clone()));
            checkpoint = Some(snapshot);
        }
        Ok((record, checkpoint))
    }

    /// 提交缓冲中的记录，不等待落盘。
    pub fn flush(&mut self) {
        if !self.buffer.is_empty() {
            self.held.push_back(Job::Segment(std::mem::take(&mut self.buffer)));
        }
    }

    /// 阻塞推进，供无界面运行使用。写入出错立即返回。
    pub fn step_blocking(&mut self) -> Result<Arc<RoundRecord>> {
        self.wait_ready()?;
        Ok(self.step()?.0)
    }

    fn wait_ready(&mut self) -> Result<()> {
        while !self.ready() {
            if let Some(e) = self.writer.shared().error() {
                return Err(RuntimeError::Unavailable(format!("日志写入失败：{e}")));
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        Ok(())
    }

    /// 提交全部剩余记录并等待落盘，返回最后持久化的轮次与模拟器。
    pub fn finish(mut self) -> (Simulation, Result<u64, String>) {
        self.flush();
        let _ = self.wait_ready();
        let undelivered = !self.held.is_empty();
        let closed = self.writer.close();
        let result = match closed {
            Ok(_) if undelivered => Err("仍有记录未能提交".into()),
            other => other,
        };
        (self.sim, result)
    }
}
