use crate::{StoreError, now_unix_ms, write_atomic};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 词条作用域（spec §6.2：`scope` 字段）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum LexiconScope {
    #[default]
    Global,
    Sector(String),
}

/// 用户自定义词条（覆盖 spec §6.2 普通词条与 §6.6 英文专名别名层）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserLexiconEntry {
    pub id: String,
    /// 标准词形（如「表见代理」或「Codex」）。
    pub term: String,
    /// 同音/误识别名列表（如 `["扣德克斯", "考德克斯"]`）。
    #[serde(default)]
    pub aliases: Vec<String>,
    /// spec §6.6：英文专名标准形（非空时表示该词条参与英文专名别名还原）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_of: Option<String>,
    /// spec §6.6：大小写规范形（缺省回退 `alias_of` 或 `term`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_form: Option<String>,
    /// 优先级权重（越大优先级越高，默认 1.0）。
    #[serde(default = "default_weight")]
    pub weight: f32,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub scope: LexiconScope,
}

fn default_weight() -> f32 {
    1.0
}

fn default_enabled() -> bool {
    true
}

impl UserLexiconEntry {
    /// 构造普通中文/法律自定义词条。
    pub fn new_term(term: impl Into<String>) -> Self {
        let term = term.into().trim().to_owned();
        let id = derive_id(&term, false);
        Self {
            id,
            term,
            aliases: Vec::new(),
            alias_of: None,
            case_form: None,
            weight: 1.0,
            enabled: true,
            scope: LexiconScope::Global,
        }
    }

    /// 构造 spec §6.6 英文专名别名词条（如 `Codex` <- `["扣德克斯", "考德克斯"]`）。
    pub fn new_english_alias(
        canonical_case: impl Into<String>,
        aliases: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let canonical = canonical_case.into().trim().to_owned();
        let id = derive_id(&canonical, true);
        let aliases = normalize_aliases(aliases.into_iter().map(Into::into));
        Self {
            id,
            term: canonical.clone(),
            aliases,
            alias_of: Some(canonical.clone()),
            case_form: Some(canonical),
            weight: 1.0,
            enabled: true,
            scope: LexiconScope::Global,
        }
    }

    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = clamp_weight(weight);
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn with_scope(mut self, scope: LexiconScope) -> Self {
        self.scope = scope;
        self
    }

    pub fn with_aliases(mut self, aliases: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.aliases = normalize_aliases(aliases.into_iter().map(Into::into));
        self
    }

    /// 是否属于 spec §6.6 英文专名别名条目。
    pub fn is_english_alias(&self) -> bool {
        self.alias_of.is_some()
            || (!self.aliases.is_empty() && self.term.chars().any(|c| c.is_ascii_alphabetic()))
    }

    /// 返回英文专名的最终拉丁大小写规范输出形。
    pub fn canonical_output(&self) -> &str {
        self.case_form
            .as_deref()
            .or(self.alias_of.as_deref())
            .unwrap_or(self.term.as_str())
    }

    fn normalize(&mut self) -> Result<(), StoreError> {
        self.term = self.term.trim().to_owned();
        if self.term.is_empty() {
            return Err(StoreError::InvalidData("词条 term 不能为空".into()));
        }
        self.aliases = normalize_aliases(self.aliases.drain(..));
        self.alias_of = self
            .alias_of
            .take()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.case_form = self
            .case_form
            .take()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.weight = clamp_weight(self.weight);
        if self.id.trim().is_empty() {
            self.id = derive_id(&self.term, self.is_english_alias());
        } else {
            self.id = self.id.trim().to_owned();
        }
        Ok(())
    }
}

fn clamp_weight(w: f32) -> f32 {
    if !w.is_finite() {
        1.0
    } else {
        w.clamp(0.1, 10.0)
    }
}

fn normalize_aliases(iter: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in iter {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn derive_id(term: &str, is_alias: bool) -> String {
    let prefix = if is_alias { "alias" } else { "term" };
    // FNV-1a 64-bit 稳定哈希，确保中文/英文词条生成确定性 ID。
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in term.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{prefix}-{hash:016x}")
}

/// 导入冲突策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImportMode {
    /// 按 `id` 或规范词形合并更新，保留现有其他词条。
    #[default]
    Merge,
    /// 清空现有用户词表并以导入内容替换。
    Replace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
}

#[derive(Serialize, Deserialize)]
struct JsonExportEnvelope {
    version: u32,
    entries: Vec<UserLexiconEntry>,
}

/// 用户自定义词表 JSONL 持久化存储（spec §6.2 / §6.6）。
#[derive(Clone, Debug)]
pub struct UserLexiconStore {
    path: PathBuf,
    entries: Vec<UserLexiconEntry>,
}

impl UserLexiconStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        let mut entries = Vec::new();
        if path.is_file() {
            let content = fs::read_to_string(&path).map_err(|source| StoreError::Io {
                path: path.clone(),
                source,
            })?;
            for (idx, line) in content.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let mut entry: UserLexiconEntry =
                    serde_json::from_str(trimmed).map_err(|source| StoreError::Json {
                        path: Some(path.clone()),
                        source,
                    })?;
                entry.normalize().map_err(|e| {
                    StoreError::InvalidData(format!("第 {} 行词条无效：{e}", idx + 1))
                })?;
                entries.push(entry);
            }
        }
        Ok(Self { path, entries })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[UserLexiconEntry] {
        &self.entries
    }

    pub fn enabled_entries(&self) -> Vec<UserLexiconEntry> {
        let mut out: Vec<UserLexiconEntry> = self
            .entries
            .iter()
            .filter(|e| e.enabled)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| b.term.chars().count().cmp(&a.term.chars().count()))
                .then_with(|| a.term.cmp(&b.term))
        });
        out
    }

    pub fn get(&self, id: &str) -> Option<&UserLexiconEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// 新增或按 `id`/同词形更新词条，并立即持久化落盘。
    pub fn upsert(&mut self, mut entry: UserLexiconEntry) -> Result<UserLexiconEntry, StoreError> {
        entry.normalize()?;
        if let Some(slot) = self
            .entries
            .iter_mut()
            .find(|e| e.id == entry.id || (e.term == entry.term && e.is_english_alias() == entry.is_english_alias()))
        {
            entry.id = slot.id.clone();
            *slot = entry.clone();
        } else {
            self.entries.push(entry.clone());
        }
        self.save()?;
        Ok(entry)
    }

    /// 编辑指定 `id` 的词条并立即落盘。
    pub fn update(
        &mut self,
        id: &str,
        mut updated: UserLexiconEntry,
    ) -> Result<UserLexiconEntry, StoreError> {
        updated.id = id.to_owned();
        updated.normalize()?;
        let slot = self
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        *slot = updated.clone();
        self.save()?;
        Ok(updated)
    }

    /// 删除词条并立即落盘。
    pub fn remove(&mut self, id: &str) -> Result<UserLexiconEntry, StoreError> {
        let pos = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        let removed = self.entries.remove(pos);
        self.save()?;
        Ok(removed)
    }

    /// 启停词条并立即落盘。
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), StoreError> {
        let slot = self
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        slot.enabled = enabled;
        self.save()
    }

    /// 调整词条优先级权重并立即落盘。
    pub fn set_weight(&mut self, id: &str, weight: f32) -> Result<(), StoreError> {
        let slot = self
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or_else(|| StoreError::NotFound(id.to_owned()))?;
        slot.weight = clamp_weight(weight);
        self.save()
    }

    pub fn save(&self) -> Result<(), StoreError> {
        let mut out = String::new();
        for entry in &self.entries {
            let line = serde_json::to_string(entry).map_err(|source| StoreError::Json {
                path: Some(self.path.clone()),
                source,
            })?;
            out.push_str(&line);
            out.push('\n');
        }
        write_atomic(&self.path, &out)
    }

    /// 导出为完整元数据 JSON（含版本号与全部字段，支持无损往返）。
    pub fn export_json(&self) -> Result<String, StoreError> {
        let env = JsonExportEnvelope {
            version: 1,
            entries: self.entries.clone(),
        };
        serde_json::to_string_pretty(&env).map_err(|source| StoreError::Json {
            path: None,
            source,
        })
    }

    /// 从 JSON 导入（兼容 `{ "version": 1, "entries": [...] }` 与裸数组 `[...]`），失败返回行/条级错误。
    pub fn import_json(
        &mut self,
        json_text: &str,
        mode: ImportMode,
    ) -> Result<ImportReport, StoreError> {
        let map_json_err = |source: serde_json::Error| {
            StoreError::InvalidData(format!(
                "JSON 第 {} 行第 {} 列格式错误：{}",
                source.line(),
                source.column(),
                source
            ))
        };
        let parsed: Vec<UserLexiconEntry> = if json_text.trim_start().starts_with('[') {
            serde_json::from_str(json_text).map_err(map_json_err)?
        } else {
            serde_json::from_str::<JsonExportEnvelope>(json_text)
                .map_err(map_json_err)?
                .entries
        };
        for (idx, entry) in parsed.iter().enumerate() {
            if entry.term.trim().is_empty() {
                return Err(StoreError::InvalidData(format!(
                    "JSON 第 {} 条词条缺少标准写法（term 为空）",
                    idx + 1
                )));
            }
        }
        self.apply_import(parsed, mode)
    }

    /// 导出为人类可读 TXT（一行一词；含别名时采用 `标准词\t别名1,别名2`）。
    pub fn export_txt(&self) -> String {
        let mut out = String::from("# LexVox 用户词表导出（每行：标准词 或 标准词\\t别名1,别名2）\n");
        for entry in &self.entries {
            if entry.aliases.is_empty() {
                out.push_str(entry.canonical_output());
            } else {
                out.push_str(entry.canonical_output());
                out.push('\t');
                out.push_str(&entry.aliases.join(","));
            }
            out.push('\n');
        }
        out
    }

    /// 从 TXT 导入（忽略空行与 `#` 注释行；支持 `标准词` 或 `标准词\t别名1,别名2`）。
    /// 格式异常的行（如仅有制表符与别名却缺少标准词、或超过 2 列）返回明确的行级错误。
    pub fn import_txt(
        &mut self,
        txt: &str,
        mode: ImportMode,
    ) -> Result<ImportReport, StoreError> {
        let mut incoming = Vec::new();
        for (idx, line) in txt.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if line.split('\t').count() > 2 {
                return Err(StoreError::InvalidData(format!(
                    "第 {line_no} 行格式错误：包含多于一个 Tab 分隔符，应为「标准词」或「标准词<TAB>别名1,别名2」"
                )));
            }
            let mut parts = line.splitn(2, '\t');
            let term = parts.next().unwrap_or("").trim();
            if term.is_empty() {
                return Err(StoreError::InvalidData(format!(
                    "第 {line_no} 行格式错误：标准词为空"
                )));
            }
            let aliases: Vec<String> = parts
                .next()
                .map(|raw| {
                    raw.split([',', '，', ';', '；'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();

            let entry = if term.chars().any(|c| c.is_ascii_alphabetic()) && !aliases.is_empty() {
                UserLexiconEntry::new_english_alias(term, aliases)
            } else {
                UserLexiconEntry::new_term(term).with_aliases(aliases)
            };
            incoming.push(entry);
        }
        self.apply_import(incoming, mode)
    }

    fn apply_import(
        &mut self,
        incoming: Vec<UserLexiconEntry>,
        mode: ImportMode,
    ) -> Result<ImportReport, StoreError> {
        if mode == ImportMode::Replace {
            self.entries.clear();
        }
        let mut report = ImportReport::default();
        for mut entry in incoming {
            if entry.normalize().is_err() {
                report.skipped += 1;
                continue;
            }
            if let Some(slot) = self.entries.iter_mut().find(|e| {
                e.id == entry.id
                    || (e.term == entry.term && e.is_english_alias() == entry.is_english_alias())
            }) {
                entry.id = slot.id.clone();
                *slot = entry;
                report.updated += 1;
            } else {
                self.entries.push(entry);
                report.added += 1;
            }
        }
        self.save()?;
        Ok(report)
    }
}

/// 纠错黑名单条目（spec §6.5 / §6.6 / §7.5：误纠一键拉黑，命中后永不替换）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlacklistEntry {
    /// 不应被改写的原文片段（如「赠予」或误触发别名的合法词）。
    pub source_text: String,
    /// `None` 表示禁止对 `source_text` 做任何替换；`Some(t)` 表示仅禁止 `source_text -> t`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_term: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_at_ms: u64,
}

/// 纠错黑名单持久化存储（JSONL）。
#[derive(Clone, Debug)]
pub struct BlacklistStore {
    path: PathBuf,
    entries: Vec<BlacklistEntry>,
}

impl BlacklistStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        let mut entries = Vec::new();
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
                let entry: BlacklistEntry =
                    serde_json::from_str(trimmed).map_err(|source| StoreError::Json {
                        path: Some(path.clone()),
                        source,
                    })?;
                if !entry.source_text.trim().is_empty() {
                    entries.push(entry);
                }
            }
        }
        Ok(Self { path, entries })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[BlacklistEntry] {
        &self.entries
    }

    pub fn add(
        &mut self,
        source_text: impl Into<String>,
        target_term: Option<String>,
        reason: Option<String>,
    ) -> Result<(), StoreError> {
        let source = source_text.into().trim().to_owned();
        if source.is_empty() {
            return Err(StoreError::InvalidData("黑名单 source_text 不能为空".into()));
        }
        let target = target_term
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if self
            .entries
            .iter()
            .any(|e| e.source_text == source && e.target_term == target)
        {
            return Ok(());
        }
        self.entries.push(BlacklistEntry {
            source_text: source,
            target_term: target,
            reason,
            created_at_ms: now_unix_ms(),
        });
        self.save()
    }

    pub fn remove(&mut self, source_text: &str, target_term: Option<&str>) -> Result<bool, StoreError> {
        let before = self.entries.len();
        self.entries
            .retain(|e| !(e.source_text == source_text && e.target_term.as_deref() == target_term));
        let changed = self.entries.len() != before;
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    pub fn is_blocked(&self, source_text: &str, target_term: &str) -> bool {
        self.entries.iter().any(|e| {
            e.source_text == source_text
                && match &e.target_term {
                    None => true,
                    Some(t) => t == target_term,
                }
        })
    }

    pub fn save(&self) -> Result<(), StoreError> {
        let mut out = String::new();
        for entry in &self.entries {
            let line = serde_json::to_string(entry).map_err(|source| StoreError::Json {
                path: Some(self.path.clone()),
                source,
            })?;
            out.push_str(&line);
            out.push('\n');
        }
        write_atomic(&self.path, &out)
    }
}
