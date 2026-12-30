use crate::{CacheConfig, StoreDirs, StoreError, ensure_private_dir, now_unix_ms};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

static CACHE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 单条本地录音缓存文件条目（spec §9.2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheEntry {
    pub file_name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified: SystemTime,
}

/// 当前缓存目录统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub file_count: usize,
    pub total_bytes: u64,
}

/// 缓存清理执行报告。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed_by_age: usize,
    pub removed_by_size: usize,
    pub removed_by_count: usize,
    pub removed_manual: usize,
    pub freed_bytes: u64,
}

impl CleanupReport {
    pub fn total_removed(&self) -> usize {
        self.removed_by_age + self.removed_by_size + self.removed_by_count + self.removed_manual
    }
}

/// 解析当前生效的录音缓存目录（用户自定义目录优先，否则 `<StoreDirs.root>/cache`）。
pub fn resolve_cache_dir(dirs: &StoreDirs, cfg: &CacheConfig) -> PathBuf {
    cfg.custom_dir
        .as_ref()
        .filter(|p| !p.as_os_str().is_empty())
        .cloned()
        .unwrap_or_else(|| dirs.cache_dir())
}

/// 校验目标缓存目录存在且当前用户可写（Unix 尝试收紧 `0700` 权限，写入并删除探针文件验证）。
pub fn validate_writable_dir(dir: &Path) -> Result<(), StoreError> {
    if dir.as_os_str().is_empty() {
        return Err(StoreError::InvalidData("缓存目录路径不能为空".into()));
    }
    if dir.exists() && !dir.is_dir() {
        return Err(StoreError::InvalidData(format!(
            "路径不是有效文件夹：{}",
            dir.display()
        )));
    }
    ensure_private_dir(dir)?;
    let probe = dir.join(format!(
        ".lexvox-write-probe-{}-{}",
        std::process::id(),
        CACHE_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = fs::File::create(&probe).map_err(|source| StoreError::Io {
        path: probe.clone(),
        source,
    })?;
    f.write_all(b"ok").map_err(|source| StoreError::Io {
        path: probe.clone(),
        source,
    })?;
    drop(f);
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// 录音缓存目录管理器：负责 PCM16 WAV 落盘、占用统计、单删、手动清空与五维清理规则（spec §9.2）。
#[derive(Clone, Debug)]
pub struct AudioCacheStore {
    dir: PathBuf,
}

impl AudioCacheStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn from_config(dirs: &StoreDirs, cfg: &CacheConfig) -> Self {
        Self::new(resolve_cache_dir(dirs, cfg))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 列出目录中所有缓存 WAV 文件（按修改时间从旧到新排序，便于最早优先淘汰）。
    pub fn list_entries(&self) -> Vec<CacheEntry> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for item in rd.flatten() {
            let path = item.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".wav") {
                continue;
            }
            if let Ok(meta) = item.metadata() {
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                entries.push(CacheEntry {
                    file_name: name.to_owned(),
                    path,
                    size_bytes: meta.len(),
                    modified,
                });
            }
        }
        entries.sort_by(|a, b| {
            a.modified
                .cmp(&b.modified)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        entries
    }

    /// 统计当前缓存目录文件数与总字节数。
    pub fn usage(&self) -> CacheUsage {
        let entries = self.list_entries();
        let total_bytes = entries.iter().map(|e| e.size_bytes).sum();
        CacheUsage {
            file_count: entries.len(),
            total_bytes,
        }
    }

    /// 将 16kHz 单声道 f32 录音写为 PCM16 WAV（文件名随机化不带案情敏感信息，Unix `0600` 权限）。
    pub fn write_recording_pcm16(
        &self,
        samples: &[f32],
        sample_rate: u32,
    ) -> Result<CacheEntry, StoreError> {
        if samples.is_empty() {
            return Err(StoreError::InvalidData("录音样本为空，无需写入缓存".into()));
        }
        ensure_private_dir(&self.dir)?;
        let ts = now_unix_ms();
        let seq = CACHE_SEQ.fetch_add(1, Ordering::Relaxed);
        let nonce = mix64(ts ^ (u64::from(std::process::id()) << 16) ^ seq);
        let file_name = format!("rec-{ts}-{nonce:08x}.wav");
        let path = self.dir.join(&file_name);

        let wav_bytes = encode_pcm16_wav_bytes(samples, sample_rate);
        fs::write(&path, &wav_bytes).map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }

        let modified = fs::metadata(&path)
            .and_then(|m| m.modified())
            .unwrap_or_else(|_| SystemTime::now());
        Ok(CacheEntry {
            file_name,
            path,
            size_bytes: wav_bytes.len() as u64,
            modified,
        })
    }

    /// 按 spec §9.2 五维清理规则执行淘汰（保留天数、总大小上限、条数上限同时生效取最严，最早优先清理）。
    pub fn enforce_retention(
        &self,
        cfg: &CacheConfig,
        now: SystemTime,
    ) -> Result<CleanupReport, StoreError> {
        let mut entries = self.list_entries();
        let mut report = CleanupReport::default();

        // 1. 保留天数规则
        if let Some(days) = cfg.retention_days {
            let max_age = Duration::from_secs(u64::from(days) * 86_400);
            let mut kept = Vec::with_capacity(entries.len());
            for entry in entries {
                let expired = now
                    .duration_since(entry.modified)
                    .is_ok_and(|age| age > max_age);
                if expired {
                    if fs::remove_file(&entry.path).is_ok() {
                        report.removed_by_age += 1;
                        report.freed_bytes += entry.size_bytes;
                    }
                } else {
                    kept.push(entry);
                }
            }
            entries = kept;
        }

        // 2. 条数上限规则（entries 已按从旧到新排序，先删最旧）
        let max_entries = cfg.max_entries.max(1);
        if entries.len() > max_entries {
            let excess = entries.len() - max_entries;
            for entry in entries.drain(0..excess) {
                if fs::remove_file(&entry.path).is_ok() {
                    report.removed_by_count += 1;
                    report.freed_bytes += entry.size_bytes;
                }
            }
        }

        // 3. 总大小上限规则（MB 按 1_000_000 字节计，与 §4.3 / §9.2 口径一致，先删最旧）
        let max_bytes = cfg.max_size_mb.max(1).saturating_mul(1_000_000);
        let mut total_bytes: u64 = entries.iter().map(|e| e.size_bytes).sum();
        let mut idx = 0usize;
        while total_bytes > max_bytes && idx < entries.len() {
            let entry = &entries[idx];
            if fs::remove_file(&entry.path).is_ok() {
                total_bytes = total_bytes.saturating_sub(entry.size_bytes);
                report.removed_by_size += 1;
                report.freed_bytes += entry.size_bytes;
            }
            idx += 1;
        }

        Ok(report)
    }

    /// 删除单条缓存录音（安全校验防路径穿越）。
    pub fn delete_entry(&self, file_name: &str) -> Result<bool, StoreError> {
        if file_name.contains(['/', '\\', '\0']) || !file_name.ends_with(".wav") {
            return Err(StoreError::InvalidData(format!(
                "非法缓存文件名：{file_name}"
            )));
        }
        let path = self.dir.join(file_name);
        if !path.is_file() {
            return Ok(false);
        }
        fs::remove_file(&path).map_err(|source| StoreError::Io { path, source })?;
        Ok(true)
    }

    /// 手动清空全部缓存录音（不触碰文字历史或自定义词表）。
    pub fn clear_all(&self) -> Result<CleanupReport, StoreError> {
        let entries = self.list_entries();
        let mut report = CleanupReport::default();
        for entry in entries {
            fs::remove_file(&entry.path).map_err(|source| StoreError::Io {
                path: entry.path.clone(),
                source,
            })?;
            report.removed_manual += 1;
            report.freed_bytes += entry.size_bytes;
        }
        Ok(report)
    }

    /// 退出时清理（若 `cfg.clear_on_exit == true` 则清空目录全部录音缓存）。
    pub fn clear_on_exit_if_enabled(&self, cfg: &CacheConfig) -> Result<CleanupReport, StoreError> {
        if cfg.clear_on_exit {
            self.clear_all()
        } else {
            Ok(CleanupReport::default())
        }
    }
}

/// 格式化字节大小为人类可读文本。
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1_000 {
        format!("{bytes} B")
    } else if bytes < 1_000_000 {
        format!("{:.1} KB", bytes as f64 / 1_000.0)
    } else if bytes < 1_000_000_000 {
        format!("{:.2} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
    }
}

fn mix64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

fn encode_pcm16_wav_bytes(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let byte_rate = sample_rate.saturating_mul(2);
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}
