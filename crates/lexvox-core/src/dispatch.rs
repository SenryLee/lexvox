use crate::queue::PendingCommitQueue;
use lexvox_inject::{InjectionConfig, InjectionMode, TextInjector};
use lexvox_store::{AuditHistoryStore, AuditRecord, now_unix_ms};
use std::sync::Arc;

/// 单次排空待上屏队列的结果摘要。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrainSummary {
    pub injected: usize,
    pub failed_error: Option<String>,
    pub remaining: usize,
}

/// 串行上屏调度器：严格按 FIFO 消费 [`PendingCommitQueue`]，落地审计四文本，
/// 失败时保留队头条目并暴露明确错误以便重试，绝不回改已上屏文本（spec §7.2 / §7.5 / §11）。
pub struct InjectionDispatcher {
    injector: Arc<dyn TextInjector>,
    injection_cfg: InjectionConfig,
    lang: String,
    lexicon_version: String,
    audit_store: Option<AuditHistoryStore>,
    audit_records: Vec<AuditRecord>,
    injected_count: usize,
    last_injected_text: String,
    last_error: Option<String>,
}

impl InjectionDispatcher {
    pub fn new(
        injector: Arc<dyn TextInjector>,
        injection_cfg: InjectionConfig,
        lang: impl Into<String>,
        lexicon_version: impl Into<String>,
    ) -> Self {
        Self {
            injector,
            injection_cfg,
            lang: lang.into(),
            lexicon_version: lexicon_version.into(),
            audit_store: None,
            audit_records: Vec::new(),
            injected_count: 0,
            last_injected_text: String::new(),
            last_error: None,
        }
    }

    pub fn with_audit_store(mut self, store: AuditHistoryStore) -> Self {
        self.audit_store = Some(store);
        self
    }

    pub fn set_injection_config(&mut self, cfg: InjectionConfig) {
        self.injection_cfg = cfg;
    }

    pub fn injection_config(&self) -> &InjectionConfig {
        &self.injection_cfg
    }

    pub fn injector(&self) -> &Arc<dyn TextInjector> {
        &self.injector
    }

    pub fn injected_count(&self) -> usize {
        self.injected_count
    }

    pub fn last_injected_text(&self) -> &str {
        &self.last_injected_text
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn audit_records(&self) -> &[AuditRecord] {
        &self.audit_records
    }

    pub fn latest_audit(&self) -> Option<&AuditRecord> {
        self.audit_records.last()
    }

    /// 尝试按 FIFO 顺序将队列中的所有已定稿（且已纠错润色）文本送入目标应用。
    ///
    /// - 成功：弹出队头、记录四文本审计（`injected_text == after_polish`），已上屏文本永不回改；
    /// - 失败：队头保留在队列中（记录重试次数与失败原因），立即停止本次排空以保 FIFO 顺序，
    ///   并写入失败审计记录（`injected_text = ""`），等待后续调用本方法重试。
    pub fn drain_queue(&mut self, queue: &mut PendingCommitQueue) -> DrainSummary {
        let mut summary = DrainSummary::default();
        let mode_label = match self.injection_cfg.mode {
            InjectionMode::Keystroke => "keystroke",
            InjectionMode::ClipboardPaste => "clipboard_paste",
        };

        while let Some(front) = queue.peek_next_mut() {
            let text_to_inject = front.after_polish.clone();
            match self.injector.inject(&text_to_inject, &self.injection_cfg) {
                Ok(_outcome) => {
                    let item = queue.pop_next().expect("刚 peek 到的队头必然存在");
                    let record = AuditRecord {
                        id: 0,
                        timestamp_ms: now_unix_ms(),
                        lang: self.lang.clone(),
                        raw_commit: item.raw_commit,
                        after_correction: item.after_correction,
                        after_polish: item.after_polish,
                        injected_text: text_to_inject.clone(),
                        edits: item.edits,
                        injection_mode: mode_label.to_owned(),
                        injection_succeeded: true,
                        injection_error: None,
                        lexicon_version: self.lexicon_version.clone(),
                    };
                    self.record_audit(record);
                    self.last_injected_text = text_to_inject;
                    self.injected_count += 1;
                    self.last_error = None;
                    summary.injected += 1;
                }
                Err(err) => {
                    let err_msg = err.to_string();
                    front.attempts += 1;
                    front.last_error = Some(err_msg.clone());
                    let record = AuditRecord {
                        id: 0,
                        timestamp_ms: now_unix_ms(),
                        lang: self.lang.clone(),
                        raw_commit: front.raw_commit.clone(),
                        after_correction: front.after_correction.clone(),
                        after_polish: front.after_polish.clone(),
                        injected_text: String::new(),
                        edits: front.edits.clone(),
                        injection_mode: mode_label.to_owned(),
                        injection_succeeded: false,
                        injection_error: Some(err_msg.clone()),
                        lexicon_version: self.lexicon_version.clone(),
                    };
                    self.record_audit(record);
                    self.last_error = Some(err_msg.clone());
                    summary.failed_error = Some(err_msg);
                    break;
                }
            }
        }

        summary.remaining = queue.len();
        summary
    }

    fn record_audit(&mut self, record: AuditRecord) {
        let saved = if let Some(store) = self.audit_store.as_mut() {
            store.append(record.clone()).unwrap_or(record)
        } else {
            record
        };
        self.audit_records.push(saved);
    }
}
