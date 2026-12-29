use crate::{StoreError, write_atomic};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 历史滚动条数上限（spec §9.3：默认 5000 条滚动）。
pub const DEFAULT_HISTORY_LIMIT: usize = 5000;

/// 纠错或润色改动类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditKind {
    Homophone,
    NearHomophone,
    StatutoryCanon,
    EnglishAlias,
    NumberFormat,
    FillerRemoval,
}

/// 单条可审计替换记录（spec §6.5 / §6.6 / §7.5）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditEdit {
    pub kind: EditKind,
    pub source: String,
    pub target: String,
    pub confidence: f32,
    pub reason: String,
}

/// 审计四文本记录（spec §7.5：原始 commit、纠错后、润色后、上屏实际）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub id: u64,
    pub timestamp_ms: u64,
    pub lang: String,
    /// 文本 1：ASR 原始定稿文本。
    pub raw_commit: String,
    /// 文本 2：同音/近音与英文专名别名纠错后文本。
    pub after_correction: String,
    /// 文本 3：数字/口头语/分段规则润色后文本。
    pub after_polish: String,
    /// 文本 4：实际送入上屏的文本（上屏失败时为空字符串，绝不伪造成功）。
    pub injected_text: String,
    #[serde(default)]
    pub edits: Vec<AuditEdit>,
    pub injection_mode: String,
    pub injection_succeeded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injection_error: Option<String>,
    pub lexicon_version: String,
}

/// 本地审计四文本历史持久化存储（JSONL，支持滚动上限与单条删除，spec §7.5 / §9.3）。
#[derive(Clone, Debug)]
pub struct AuditHistoryStore {
    path: PathBuf,
    max_entries: usize,
    next_id: u64,
    records: Vec<AuditRecord>,
}

impl AuditHistoryStore {
    pub fn open(path: impl Into<PathBuf>, max_entries: usize) -> Result<Self, StoreError> {
        let path = path.into();
        let mut records = Vec::new();
        let mut max_id = 0u64;
        if path.is_file() {
            let content = fs::read_to_string(&path).map_err(|source| StoreError::Io {
                path: path.clone(),
                source,
            })?;
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let rec: AuditRecord =
                    serde_json::from_str(trimmed).map_err(|source| StoreError::Json {
                        path: Some(path.clone()),
                        source,
                    })?;
                max_id = max_id.max(rec.id);
                records.push(rec);
            }
        }
        Ok(Self {
            path,
            max_entries: max_entries.max(1),
            next_id: max_id + 1,
            records,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn records(&self) -> &[AuditRecord] {
        &self.records
    }

    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// 调整历史滚动保留上限；若当前条数超限则立即裁剪最旧记录并落盘。
    pub fn set_max_entries(&mut self, max_entries: usize) -> Result<(), StoreError> {
        self.max_entries = max_entries.max(1);
        if self.records.len() > self.max_entries {
            let drop_count = self.records.len() - self.max_entries;
            self.records.drain(0..drop_count);
            self.save()?;
        }
        Ok(())
    }

    /// 从磁盘重新加载历史记录（供 UI 在管线写入新记录后刷新视图）。
    pub fn reload(&mut self) -> Result<(), StoreError> {
        let reopened = Self::open(&self.path, self.max_entries)?;
        self.records = reopened.records;
        self.next_id = reopened.next_id;
        Ok(())
    }

    pub fn append(&mut self, mut record: AuditRecord) -> Result<AuditRecord, StoreError> {
        if record.id == 0 {
            record.id = self.next_id;
            self.next_id += 1;
        } else {
            self.next_id = self.next_id.max(record.id + 1);
        }
        self.records.push(record.clone());
        if self.records.len() > self.max_entries {
            let drop_count = self.records.len() - self.max_entries;
            self.records.drain(0..drop_count);
        }
        self.save()?;
        Ok(record)
    }

    pub fn delete(&mut self, id: u64) -> Result<bool, StoreError> {
        let before = self.records.len();
        self.records.retain(|r| r.id != id);
        let changed = self.records.len() != before;
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    pub fn clear(&mut self) -> Result<(), StoreError> {
        self.records.clear();
        self.save()
    }

    pub fn save(&self) -> Result<(), StoreError> {
        let mut out = String::new();
        for rec in &self.records {
            let line = serde_json::to_string(rec).map_err(|source| StoreError::Json {
                path: Some(self.path.clone()),
                source,
            })?;
            out.push_str(&line);
            out.push('\n');
        }
        write_atomic(&self.path, &out)
    }
}
