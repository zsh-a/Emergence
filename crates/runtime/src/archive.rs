//! 带校验的二进制段：事件段与检查点共用同一种容器。
//!
//! 布局（小端）：魔数 8 ｜ 格式 u32 ｜ 类型 u32 ｜ 标志 u32 ｜ 首末轮次 2×u64 ｜
//! 首末事件 2×u64 ｜ 载荷长度 u64 ｜ 载荷 CRC32 ｜ 头部 CRC32 ｜ 载荷。

use crate::error::{IoContext, Result, RuntimeError};
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

const MAGIC: &[u8; 8] = b"EMERGNCE";
pub const ARCHIVE_FORMAT: u32 = 1;
const FLAG_ZSTD: u32 = 1;
const HEADER: usize = 8 + 4 * 3 + 8 * 5 + 4 * 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Section {
    Events = 1,
    Checkpoint = 2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    pub first_round: u64,
    pub last_round: u64,
    pub first_event: u64,
    pub last_event: u64,
}

pub fn encode<T: Serialize>(section: Section, range: Range, value: &T) -> Result<Vec<u8>> {
    let archive = |e: postcard::Error| RuntimeError::Archive(format!("编码失败：{e}"));
    let payload = postcard::to_allocvec(value).map_err(archive)?;
    #[cfg(feature = "compress")]
    let (payload, flags) =
        (zstd::encode_all(payload.as_slice(), 3).context(|| "压缩归档段".into())?, FLAG_ZSTD);
    #[cfg(not(feature = "compress"))]
    let flags = 0u32;

    let mut out = Vec::with_capacity(HEADER + payload.len());
    out.extend_from_slice(MAGIC);
    for v in [ARCHIVE_FORMAT, section as u32, flags] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let Range { first_round, last_round, first_event, last_event } = range;
    for v in [first_round, last_round, first_event, last_event, payload.len() as u64] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    let header_crc = crc32fast::hash(&out);
    out.extend_from_slice(&header_crc.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode<T: DeserializeOwned>(section: Section, bytes: &[u8]) -> Result<(Range, T)> {
    let bad = |m: &str| RuntimeError::Archive(m.to_owned());
    if bytes.len() < HEADER {
        return Err(bad("段长度不足"));
    }
    let (header, payload) = bytes.split_at(HEADER);
    let u32_at = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().expect("定长"));
    let u64_at = |i: usize| u64::from_le_bytes(header[i..i + 8].try_into().expect("定长"));
    if &header[..8] != MAGIC {
        return Err(bad("不是 Emergence 归档段"));
    }
    if u32_at(8) != ARCHIVE_FORMAT {
        return Err(RuntimeError::Archive(format!(
            "格式版本 {}，本程序支持 {ARCHIVE_FORMAT}",
            u32_at(8)
        )));
    }
    if crc32fast::hash(&header[..HEADER - 4]) != u32_at(HEADER - 4) {
        return Err(bad("头部校验失败"));
    }
    if u32_at(12) != section as u32 {
        return Err(bad("段类型不符"));
    }
    if u64_at(52) != payload.len() as u64 {
        return Err(bad("载荷长度不符，文件可能被截断"));
    }
    if crc32fast::hash(payload) != u32_at(60) {
        return Err(bad("载荷校验失败"));
    }
    let range = Range {
        first_round: u64_at(20),
        last_round: u64_at(28),
        first_event: u64_at(36),
        last_event: u64_at(44),
    };
    let parse = |bytes: &[u8]| {
        postcard::from_bytes(bytes).map_err(|e| RuntimeError::Archive(format!("解码失败：{e}")))
    };
    let value = match u32_at(16) {
        0 => parse(payload)?,
        #[cfg(feature = "compress")]
        FLAG_ZSTD => parse(&zstd::decode_all(payload).context(|| "解压归档段".into())?)?,
        FLAG_ZSTD => return Err(bad("该段使用 zstd 压缩，请用 --features compress 构建")),
        other => return Err(RuntimeError::Archive(format!("未知标志 {other}"))),
    };
    Ok((range, value))
}

/// 写临时文件、落盘、再改名，读者不会看到半个文件。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let write = || -> std::io::Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        // 目录项也要落盘；Windows 不支持打开目录，忽略即可
        if let Some(Ok(dir)) = path.parent().map(File::open) {
            let _ = dir.sync_all();
        }
        Ok(())
    };
    write().context(|| format!("写入 {}", path.display()))
}
