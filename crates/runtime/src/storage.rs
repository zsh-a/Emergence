//! 单次运行的目录：manifest.toml、events/、checkpoints/、metrics/。

use crate::archive::{self, Range, Section};
use crate::config::Config;
use crate::error::{IoContext, Result, RuntimeError};
use crate::sim::{RoundRecord, Seeds, SimSnapshot};
use emergence_core::{RNG_ALGORITHM, scenario::SCENARIO_VERSION};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 磁盘上始终保留的余量。
const RESERVE: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    pub version: String,
    /// core、learning、runtime 源码与锁文件的摘要。
    pub source_digest: String,
    pub rustc: String,
    pub target: String,
    pub profile: String,
    pub burn: String,
}

impl Build {
    pub fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").into(),
            source_digest: env!("EMERGENCE_SOURCE_DIGEST").into(),
            rustc: env!("EMERGENCE_RUSTC").into(),
            target: env!("EMERGENCE_TARGET").into(),
            profile: env!("EMERGENCE_PROFILE").into(),
            burn: emergence_learning::BURN_VERSION.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub parent: String,
    pub round: u64,
    pub change: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub run_id: String,
    pub created_unix_ms: u64,
    pub scenario_version: String,
    pub rng_algorithm: String,
    /// 本运行可用的最早状态，普通运行为 0。
    pub start_round: u64,
    pub scripted: bool,
    pub seeds: Seeds,
    pub build: Build,
    pub branch: Option<Branch>,
    pub config: Config,
}

impl Manifest {
    pub fn new(config: &Config, start: &SimSnapshot, branch: Option<Branch>) -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        Self {
            format: archive::ARCHIVE_FORMAT,
            run_id: format!("e01-s{}-{:x}", start.seeds.matching, now),
            created_unix_ms: (now / 1_000_000) as u64,
            scenario_version: SCENARIO_VERSION.into(),
            rng_algorithm: RNG_ALGORITHM.into(),
            start_round: start.round(),
            scripted: !start.script.is_empty(),
            seeds: start.seeds,
            build: Build::current(),
            branch,
            config: config.clone(),
        }
    }
}

/// 已提交到索引的事件段。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub range: Range,
    pub file: String,
}

impl Segment {
    fn line(&self) -> String {
        let r = &self.range;
        let body = format!(
            "{} {} {} {} {}",
            r.first_round, r.last_round, r.first_event, r.last_event, self.file
        );
        format!("{body} {:08x}\n", crc32fast::hash(body.as_bytes()))
    }

    fn parse(line: &str) -> Option<Self> {
        let (body, crc) = line.rsplit_once(' ')?;
        if u32::from_str_radix(crc, 16).ok()? != crc32fast::hash(body.as_bytes()) {
            return None;
        }
        let mut parts = body.splitn(5, ' ');
        let mut number = || parts.next()?.parse().ok();
        let range = Range {
            first_round: number()?,
            last_round: number()?,
            first_event: number()?,
            last_event: number()?,
        };
        Some(Self { range, file: parts.next()?.to_owned() })
    }
}

#[derive(Debug)]
pub struct RunDir {
    pub path: PathBuf,
    pub manifest: Manifest,
    /// 持有期间独占写权限，随句柄关闭自动释放。
    _lock: Option<File>,
}

/// 打开归档时恢复出的连续、通过校验的部分。
pub struct Recovered {
    pub segments: Vec<Segment>,
    pub checkpoints: Vec<Arc<SimSnapshot>>,
    /// 被忽略的内容及原因。原件保持不动。
    pub warnings: Vec<String>,
}

impl RunDir {
    pub fn create(root: &Path, manifest: Manifest) -> Result<Self> {
        let path = root.join(&manifest.run_id);
        fs::create_dir_all(root).context(|| format!("创建 {}", root.display()))?;
        fs::create_dir(&path).context(|| format!("创建 {}", path.display()))?;
        for sub in ["events", "checkpoints", "metrics"] {
            fs::create_dir(path.join(sub)).context(|| format!("创建 {sub}"))?;
        }
        let text =
            toml::to_string_pretty(&manifest).map_err(|e| RuntimeError::Archive(e.to_string()))?;
        archive::write_atomic(&path.join("manifest.toml"), text.as_bytes())?;
        let lock = Some(Self::lock(&path)?);
        Ok(Self { path, manifest, _lock: lock })
    }

    /// `write` 为真时取得独占锁，供继续运行使用。
    pub fn open(path: &Path, write: bool) -> Result<Self> {
        let file = path.join("manifest.toml");
        let text = fs::read_to_string(&file).context(|| format!("读取 {}", file.display()))?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|e| RuntimeError::Archive(format!("清单：{e}")))?;
        if manifest.format != archive::ARCHIVE_FORMAT {
            return Err(RuntimeError::Archive(format!(
                "清单格式版本 {}，本程序支持 {}",
                manifest.format,
                archive::ARCHIVE_FORMAT
            )));
        }
        if manifest.rng_algorithm != RNG_ALGORITHM || manifest.scenario_version != SCENARIO_VERSION
        {
            return Err(RuntimeError::Archive(format!(
                "归档使用 {} / {}，本程序为 {SCENARIO_VERSION} / {RNG_ALGORITHM}",
                manifest.scenario_version, manifest.rng_algorithm
            )));
        }
        manifest.config.validate()?;
        let lock = if write { Some(Self::lock(path)?) } else { None };
        Ok(Self { path: path.to_owned(), manifest, _lock: lock })
    }

    fn lock(path: &Path) -> Result<File> {
        let file = File::create(path.join("run.lock")).context(|| "创建运行锁".into())?;
        file.try_lock().map_err(|_| {
            RuntimeError::Unavailable(format!("{} 正被另一个进程写入", path.display()))
        })?;
        Ok(file)
    }

    fn index_path(&self) -> PathBuf {
        self.path.join("events/index.txt")
    }

    /// 写入一个事件段，并在段落盘之后才提交索引。
    pub fn append(&self, records: &[Arc<RoundRecord>]) -> Result<Segment> {
        let (Some(first), Some(last)) = (records.first(), records.last()) else {
            return Err(RuntimeError::Archive("空事件段".into()));
        };
        let range = Range {
            first_round: first.round,
            last_round: last.round,
            first_event: first.events.first().map_or(0, |e| e.id.0),
            last_event: last.events.last().map_or(0, |e| e.id.0),
        };
        let plain: Vec<&RoundRecord> = records.iter().map(|r| &**r).collect();
        let bytes = archive::encode(Section::Events, range, &plain)?;
        self.require_space(bytes.len() as u64)?;
        let file = format!("seg-{:010}.bin", range.first_round);
        archive::write_atomic(&self.path.join("events").join(&file), &bytes)?;
        let segment = Segment { range, file };
        let index = self.index_path();
        let commit = || -> std::io::Result<()> {
            let mut f = OpenOptions::new().create(true).append(true).open(&index)?;
            let before = f.metadata()?.len();
            let done = f.write_all(segment.line().as_bytes()).and_then(|()| f.sync_all());
            if done.is_err() {
                // 撤掉写了一半的行，否则重试成功后其后的段都会失去连续性
                let _ = f.set_len(before);
            }
            done
        };
        commit().context(|| format!("提交索引 {}", index.display()))?;
        Ok(segment)
    }

    pub fn save_checkpoint(&self, snapshot: &SimSnapshot) -> Result<()> {
        let round = snapshot.round();
        let range = Range { first_round: round, last_round: round, ..Default::default() };
        let bytes = archive::encode(Section::Checkpoint, range, snapshot)?;
        self.require_space(bytes.len() as u64)?;
        let path = self.path.join(format!("checkpoints/ckpt-{round:010}.bin"));
        archive::write_atomic(&path, &bytes)
    }

    pub fn save_metrics<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        write_json(&self.path.join("metrics").join(name), value)
    }

    pub fn read_segment(&self, segment: &Segment) -> Result<Vec<Arc<RoundRecord>>> {
        read_segment(&self.path, segment)
    }

    pub fn require_space(&self, bytes: u64) -> Result<()> {
        require_space(&self.path, bytes)
    }

    /// 只恢复连续且通过校验的事件段。
    pub fn recover(&self) -> Result<Recovered> {
        let mut warnings = Vec::new();
        let index = fs::read_to_string(self.index_path()).unwrap_or_default();
        let mut segments: Vec<Segment> = Vec::new();
        let mut next_round = self.manifest.start_round + 1;
        let mut next_event = None;
        for line in index.lines() {
            let Some(segment) = Segment::parse(line) else {
                warnings.push(format!("第 {next_round} 轮起的索引行损坏，其后内容未载入"));
                break;
            };
            let r = segment.range;
            if r.first_round != next_round || next_event.is_some_and(|e| e != r.first_event) {
                warnings.push(format!("{} 与前一段不连续，其后内容未载入", segment.file));
                break;
            }
            if let Err(e) = self.read_segment(&segment) {
                warnings.push(format!("{}：{e}；其后内容未载入", segment.file));
                break;
            }
            next_round = r.last_round + 1;
            next_event = Some(r.last_event + 1);
            segments.push(segment);
        }
        let durable = next_round - 1;

        let dir = self.path.join("checkpoints");
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .context(|| format!("读取 {}", dir.display()))?
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "bin"))
            .collect();
        files.sort();
        let mut checkpoints = Vec::new();
        for path in files {
            let load = || {
                let bytes = fs::read(&path).context(|| "读取检查点".into())?;
                archive::decode::<SimSnapshot>(Section::Checkpoint, &bytes)
            };
            match load() {
                Ok((_, s)) if s.round() <= durable => checkpoints.push(Arc::new(s)),
                Ok((_, s)) => warnings.push(format!(
                    "检查点第 {} 轮晚于最后已提交的第 {durable} 轮，未采用",
                    s.round()
                )),
                Err(e) => warnings.push(format!("{}：{e}", path.display())),
            }
        }
        if checkpoints.first().is_none_or(|s| s.round() != self.manifest.start_round) {
            return Err(RuntimeError::Archive("缺少起始检查点，无法重演".into()));
        }
        Ok(Recovered { segments, checkpoints, warnings })
    }

    /// 继续写入之前，让索引只保留有效段。损坏的段文件改名保留。
    pub fn repair_index(&self, valid: &[Segment]) -> Result<()> {
        let text: String = valid.iter().map(Segment::line).collect();
        let path = self.index_path();
        if fs::read_to_string(&path).unwrap_or_default() == text {
            return Ok(());
        }
        if path.exists() {
            let backup = path.with_extension("damaged.txt");
            fs::copy(&path, backup).context(|| "备份损坏的索引".into())?;
        }
        let events = self.path.join("events");
        for entry in fs::read_dir(&events).context(|| "读取事件目录".into())?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".bin") && !valid.iter().any(|s| s.file == name) {
                let kept = events.join(format!("{name}.damaged"));
                fs::rename(entry.path(), kept).context(|| format!("保留 {name}"))?;
            }
        }
        archive::write_atomic(&path, text.as_bytes())
    }
}

pub fn read_segment(run: &Path, segment: &Segment) -> Result<Vec<Arc<RoundRecord>>> {
    let path = run.join("events").join(&segment.file);
    let bytes = fs::read(&path).context(|| format!("读取 {}", path.display()))?;
    let (range, records) = archive::decode::<Vec<RoundRecord>>(Section::Events, &bytes)?;
    let expected = range.first_round..=range.last_round;
    if range != segment.range || !records.iter().map(|r| r.round).eq(expected) {
        return Err(RuntimeError::Archive("段内容与索引不符".into()));
    }
    Ok(records.into_iter().map(Arc::new).collect())
}

pub fn require_space(path: &Path, bytes: u64) -> Result<()> {
    let available =
        fs4::available_space(path).context(|| format!("查询 {} 的可用空间", path.display()))?;
    let needed = bytes.saturating_add(RESERVE);
    if available < needed {
        return Err(RuntimeError::Space { needed, available });
    }
    Ok(())
}

/// 完整日志的空间上估，按未压缩计。
pub fn estimate_log_bytes(config: &Config, rounds: u64) -> u64 {
    use crate::config::LearningDetail::*;
    let agents = (config.world.groups * config.world.agents_per_group) as u64;
    let learning = match config.recording.learning_detail {
        None => 0,
        Scalars => 24,
        // 每人至多 28 个可达表项，每项 14 字节
        Entries => 24 + 28 * 14,
    };
    let checkpoints = rounds / config.experiment.snapshot_interval_interactive + 1;
    rounds * agents * (90 + learning) + checkpoints * agents * 400
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let text =
        serde_json::to_string_pretty(value).map_err(|e| RuntimeError::Archive(e.to_string()))?;
    archive::write_atomic(path, text.as_bytes())
}
