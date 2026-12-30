use crate::queue::PendingCommitQueue;
use lexvox_inject::{
    InjectError, InjectionConfig, InjectionMode, SessionSpanTracker, TargetAppInfo, TextInjector,
};
use lexvox_store::{AuditHistoryStore, AuditRecord, now_unix_ms};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

/// 单次排空待上屏队列的结果摘要。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrainSummary {
    pub injected: usize,
    pub failed_error: Option<String>,
    pub remaining: usize,
}

/// P5 流式合批节流间隔（ms，120–200ms 区间取 140ms 兼顾跟手与低抖动）。
const STREAM_PARTIAL_THROTTLE_MS: u64 = 140;
/// P5 不稳定尾部暂缓落字字符数（末尾 1–2 个声学未定格字暂不落键，待连续一致或超时再落，减少退格闪烁）。
const UNSTABLE_TAIL_CHARS: usize = 2;
/// 尾部在无新变化超过该时长后自动定格落字（ms）。
const TAIL_STABILIZE_MS: u64 = 260;
/// 内存中仅常驻最近 100 条审计记录（完整 5000 条持久化在 JSONL 磁盘），控制闲置常驻内存。
const MAX_IN_MEMORY_AUDIT_RECORDS: usize = 100;

/// 串行上屏调度器（支持 2026-12-30 流式直入输入框 + P5 节流合批/最小差量修订 + 四文本审计）：
/// - `Keystroke` 模式下：partial 文本经 140ms 合批与不稳定尾部暂缓后按最小公共前缀差量写入当前聚焦输入框，
///   严禁整段删了重打，严禁删除区间外任何字符；定稿纠错在「本会话已插入区间」内原位替换完成；
///   一旦检测到切换应用、移动光标、进入密码框或手动键入，立即安全收尾停止注入；
/// - `ClipboardPaste` 模式下：不在 partial 阶段伪装流式，定稿后经剪贴板保存/粘贴/恢复路径整句送入；
/// - 失败时保留队头（若未曾流式插入）或保留既有屏幕文本不强改，并暴露清晰错误原因。
pub struct InjectionDispatcher {
    injector: Arc<dyn TextInjector>,
    injection_cfg: InjectionConfig,
    lang: String,
    lexicon_version: String,
    audit_store: Option<AuditHistoryStore>,
    history_enabled: bool,
    hook_enabled: bool,
    hook_path: String,
    audit_records: Vec<AuditRecord>,
    injected_count: usize,
    last_injected_text: String,
    last_error: Option<String>,
    /// 本次听写会话的区间追踪器（仅在听写期间激活）。
    active_span: Option<SessionSpanTracker>,
    /// 最近一次开始聆听时捕获的目标应用与编辑区快照（供设置页诊断展示）。
    last_captured_target: Option<TargetAppInfo>,
    /// 中途切窗 / 移动光标 / 手动编辑导致安全停手时的说明。
    last_guard_notice: Option<String>,
    /// P5 节流合批状态：上次实际发键时间、上次收到的原始 partial 及其到达时间。
    last_partial_emit_at: Option<Instant>,
    last_raw_partial: String,
    last_raw_partial_at: Option<Instant>,
    /// 本次会话累计修订次数与重打字数快照（即使会话结束释放 active_span 后也保留供诊断显示）。
    last_session_revisions: u64,
    last_session_retyped_chars: usize,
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
            history_enabled: true,
            hook_enabled: false,
            hook_path: String::new(),
            audit_records: Vec::new(),
            injected_count: 0,
            last_injected_text: String::new(),
            last_error: None,
            active_span: None,
            last_captured_target: None,
            last_guard_notice: None,
            last_partial_emit_at: None,
            last_raw_partial: String::new(),
            last_raw_partial_at: None,
            last_session_revisions: 0,
            last_session_retyped_chars: 0,
        }
    }

    pub fn with_audit_store(mut self, store: AuditHistoryStore) -> Self {
        self.audit_store = Some(store);
        self
    }

    pub fn set_injection_config(&mut self, cfg: InjectionConfig) {
        self.injection_cfg = cfg;
    }

    pub fn set_lang(&mut self, lang: impl Into<String>) {
        self.lang = lang.into();
    }

    pub fn set_history_config(&mut self, enabled: bool, max_entries: usize) {
        self.history_enabled = enabled;
        if let Some(store) = self.audit_store.as_mut() {
            let _ = store.set_max_entries(max_entries);
        }
    }

    pub fn set_transcription_hook(&mut self, enabled: bool, path: impl Into<String>) {
        self.hook_enabled = enabled;
        self.hook_path = path.into();
    }

    pub fn clear_audit_history(&mut self) {
        self.audit_records.clear();
        if let Some(store) = self.audit_store.as_mut() {
            let _ = store.clear();
        }
    }

    pub fn delete_audit_record(&mut self, id: u64) {
        self.audit_records.retain(|r| r.id != id);
        if let Some(store) = self.audit_store.as_mut() {
            let _ = store.delete(id);
        }
    }

    pub fn clear_last_error(&mut self) {
        self.last_error = None;
        self.last_guard_notice = None;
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

    pub fn last_guard_notice(&self) -> Option<&str> {
        self.last_guard_notice.as_deref()
    }

    pub fn last_captured_target(&self) -> Option<&TargetAppInfo> {
        self.last_captured_target.as_ref()
    }

    pub fn captured_target_summary(&self) -> String {
        self.last_captured_target
            .as_ref()
            .map(TargetAppInfo::short_summary)
            .unwrap_or_else(|| "尚未捕获目标窗口".to_owned())
    }

    pub fn streaming_inserted_text(&self) -> &str {
        self.active_span
            .as_ref()
            .map(SessionSpanTracker::inserted_text)
            .unwrap_or("")
    }

    pub fn streaming_revision_count(&self) -> u64 {
        self.active_span
            .as_ref()
            .map(SessionSpanTracker::revision_count)
            .unwrap_or(self.last_session_revisions)
    }

    pub fn streaming_retyped_chars(&self) -> usize {
        self.active_span
            .as_ref()
            .map(SessionSpanTracker::retyped_chars)
            .unwrap_or(self.last_session_retyped_chars)
    }

    pub fn audit_records(&self) -> &[AuditRecord] {
        &self.audit_records
    }

    pub fn latest_audit(&self) -> Option<&AuditRecord> {
        self.audit_records.last()
    }

    /// 开始一次新的听写会话：捕获当前前台进程、聚焦编辑区与光标偏移。
    ///
    /// 若捕获到密码框或终端（在直键入流式模式下），立即返回清晰错误避免盲录丢失。
    pub fn begin_streaming_session(&mut self) -> Result<Option<TargetAppInfo>, String> {
        let target = self.injector.capture_target();
        self.last_captured_target = target.clone();
        self.last_guard_notice = None;
        self.last_error = None;

        if let Some(t) = &target {
            if t.is_secure_field {
                let err = InjectError::SecureInputActive {
                    guidance: "当前焦点位于密码框或系统安全输入区，已拒绝注入；请切到普通输入框后说话。"
                        .to_owned(),
                }
                .to_string();
                self.last_error = Some(err.clone());
                self.active_span = None;
                return Err(err);
            }
            if t.is_terminal && self.injection_cfg.mode == InjectionMode::Keystroke {
                let err = InjectError::TerminalTargetUnsupported {
                    app_name: if t.app_name.is_empty() {
                        t.bundle_id.clone()
                    } else {
                        t.app_name.clone()
                    },
                    guidance: "终端窗口不支持安全区间退格修订；请切至普通输入框，或在设置 → 输入与上屏切换为「剪贴板粘贴」模式。"
                        .to_owned(),
                }
                .to_string();
                self.last_error = Some(err.clone());
                self.active_span = None;
                return Err(err);
            }
        }

        self.active_span = Some(SessionSpanTracker::start_session(target.clone()));
        self.last_partial_emit_at = None;
        self.last_raw_partial.clear();
        self.last_raw_partial_at = None;
        self.last_session_revisions = 0;
        self.last_session_retyped_chars = 0;
        Ok(target)
    }

    /// 立即同步 partial 文本到目标框（供确定性单测与收尾直接调用）。
    pub fn sync_streaming_partial(&mut self, partial_text: &str) -> Result<bool, String> {
        self.sync_streaming_partial_inner(partial_text, true)
    }

    /// P5 节流合批 + 不稳定尾部暂缓 + 防整段刷新守卫的流式 partial 同步（实时听写主链路）。
    pub fn sync_streaming_partial_throttled(&mut self, partial_text: &str) -> Result<bool, String> {
        self.sync_streaming_partial_inner(partial_text, false)
    }

    fn sync_streaming_partial_inner(
        &mut self,
        partial_text: &str,
        force_immediate: bool,
    ) -> Result<bool, String> {
        if self.injection_cfg.mode != InjectionMode::Keystroke {
            return Ok(false);
        }
        let Some(tracker) = self.active_span.as_mut() else {
            return Ok(false);
        };
        if tracker.is_aborted() {
            return Ok(false);
        }

        let now = Instant::now();
        let target_text: String = if force_immediate {
            partial_text.to_owned()
        } else {
            let changed_from_prev = partial_text != self.last_raw_partial;
            if changed_from_prev {
                self.last_raw_partial_at = Some(now);
            }
            // 合批节流：距上次落键不足 140ms 时先合批，避免每帧触发退格/键入抖动
            if let Some(last_emit) = self.last_partial_emit_at
                && now.duration_since(last_emit) < Duration::from_millis(STREAM_PARTIAL_THROTTLE_MS)
            {
                if changed_from_prev {
                    self.last_raw_partial = partial_text.to_owned();
                }
                return Ok(false);
            }

            // 不稳定尾部暂缓：尾部 1–2 个声学未定格字符在刚变动且未连续一致时暂不落字，
            // 待下一次 partial 确认或超过 260ms 静止后再自然补齐
            let stable = compute_stable_partial_prefix(
                &self.last_raw_partial,
                partial_text,
                !changed_from_prev
                    && self
                        .last_raw_partial_at
                        .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(TAIL_STABILIZE_MS)),
            );
            if changed_from_prev {
                self.last_raw_partial = partial_text.to_owned();
            }
            stable
        };

        if target_text.is_empty() {
            return Ok(false);
        }

        let live = self.injector.capture_target();
        if let Err(reason) = tracker.verify_live_target(live.as_ref()) {
            self.last_guard_notice = Some(reason);
            return Ok(false);
        }

        let diff = tracker.plan_update(&target_text);
        if diff.is_noop() {
            return Ok(false);
        }

        // P5 防整段大段刷新守卫：流式中间态若引擎突然在句首插入书名号/标点导致需回删超过 6 字且超过已写文本一半，
        // 不在句中做破坏性整段删改，而是保留既有前缀继续平滑等待定稿时一次性完成精准原位替换。
        let inserted_len = tracker.inserted_char_count();
        if !force_immediate
            && inserted_len >= 8
            && diff.delete_chars > 6
            && diff.delete_chars.saturating_mul(2) > inserted_len
        {
            return Ok(false);
        }

        match self.injector.apply_streaming_diff(
            diff.delete_chars,
            &diff.insert_text,
            &self.injection_cfg,
        ) {
            Ok(_) => {
                let live_after = self.injector.capture_target();
                tracker.record_applied_diff(&target_text, &diff, live_after.as_ref());
                self.last_session_revisions = tracker.revision_count();
                self.last_session_retyped_chars = tracker.retyped_chars();
                self.last_partial_emit_at = Some(now);
                self.last_error = None;
                Ok(true)
            }
            Err(err) => {
                let msg = err.to_string();
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    /// Esc 取消聆听时，若仍在同一目标且光标未动，仅安全撤回本句尚未定稿的流式区间，绝不碰已锁定句与前后文。
    pub fn cancel_streaming_open_span(&mut self) {
        if self.injection_cfg.mode != InjectionMode::Keystroke {
            self.active_span = None;
            return;
        }
        if let Some(mut tracker) = self.active_span.take() {
            let delete_chars = tracker.inserted_char_count();
            if delete_chars > 0 && !tracker.is_aborted() {
                let live = self.injector.capture_target();
                if tracker.verify_live_target(live.as_ref()).is_ok() {
                    let _ = self
                        .injector
                        .apply_streaming_diff(delete_chars, "", &self.injection_cfg);
                }
            }
        }
    }

    pub fn end_streaming_session(&mut self) {
        self.active_span = None;
    }

    /// 消费已定稿队列：
    /// - 若本会话处于 `Keystroke` 流式模式，对每条定稿执行「已插入区间内原位差量替换」完成法律纠错与条号还原，
    ///   并推进区间锚点锁定本句；若中途已触发切窗/移光标守卫，保留屏幕上既有文本不再强改，绝不串扰新窗口；
    /// - 否则（剪贴板粘贴模式或手动重试）退回标准 `drain_queue`。
    pub fn finalize_streaming_commits(&mut self, queue: &mut PendingCommitQueue) -> DrainSummary {
        if self.active_span.is_none() || self.injection_cfg.mode != InjectionMode::Keystroke {
            return self.drain_queue(queue);
        }

        let mut summary = DrainSummary::default();
        while let Some(front) = queue.peek_next_mut() {
            let mut final_text = front.after_polish.clone();
            if self.hook_enabled
                && !self.hook_path.trim().is_empty()
                && let Ok(rewritten) = run_transcription_hook(
                    self.hook_path.trim(),
                    &final_text,
                    Duration::from_secs(3),
                )
            {
                final_text = rewritten;
            }

            let Some(tracker) = self.active_span.as_mut() else {
                break;
            };

            let live = self.injector.capture_target();
            if let Err(reason) = tracker.verify_live_target(live.as_ref()) {
                // 中途切换窗口/移动光标/手工键入：安全收尾，保留既有已输入文本，绝不碰当前新焦点！
                let partial_already_in_box = tracker.inserted_text().to_owned();
                self.last_guard_notice = Some(reason.clone());
                let item = queue.pop_next().expect("刚 peek 到的队头必然存在");
                let record = AuditRecord {
                    id: 0,
                    timestamp_ms: now_unix_ms(),
                    lang: self.lang.clone(),
                    raw_commit: item.raw_commit,
                    after_correction: item.after_correction,
                    after_polish: item.after_polish,
                    injected_text: partial_already_in_box,
                    edits: item.edits,
                    injection_mode: "streaming_keystroke_guarded".to_owned(),
                    injection_succeeded: false,
                    injection_error: Some(reason.clone()),
                    lexicon_version: self.lexicon_version.clone(),
                };
                self.record_audit(record);
                break;
            }

            let diff = tracker.plan_update(&final_text);
            let apply_res = if diff.is_noop() {
                Ok(())
            } else {
                self.injector
                    .apply_streaming_diff(diff.delete_chars, &diff.insert_text, &self.injection_cfg)
                    .map(|_| ())
            };

            match apply_res {
                Ok(()) => {
                    let live_after = self.injector.capture_target();
                    tracker.record_applied_diff(&final_text, &diff, live_after.as_ref());
                    self.last_session_revisions = tracker.revision_count();
                    self.last_session_retyped_chars = tracker.retyped_chars();
                    tracker.seal_current_span(live_after.as_ref());
                    self.last_raw_partial.clear();
                    self.last_partial_emit_at = None;

                    let item = queue.pop_next().expect("刚 peek 到的队头必然存在");
                    let record = AuditRecord {
                        id: 0,
                        timestamp_ms: now_unix_ms(),
                        lang: self.lang.clone(),
                        raw_commit: item.raw_commit,
                        after_correction: item.after_correction,
                        after_polish: item.after_polish,
                        injected_text: final_text.clone(),
                        edits: item.edits,
                        injection_mode: "streaming_keystroke".to_owned(),
                        injection_succeeded: true,
                        injection_error: None,
                        lexicon_version: self.lexicon_version.clone(),
                    };
                    self.record_audit(record);
                    self.last_injected_text = final_text;
                    self.injected_count += 1;
                    self.last_error = None;
                    summary.injected += 1;
                }
                Err(err) => {
                    let err_msg = err.to_string();
                    let had_partial = tracker.inserted_char_count() > 0;
                    let partial_inserted = if had_partial {
                        let s = tracker.inserted_text().to_owned();
                        tracker.seal_current_span(None);
                        s
                    } else {
                        String::new()
                    };
                    front.attempts += 1;
                    front.last_error = Some(err_msg.clone());
                    let record = AuditRecord {
                        id: 0,
                        timestamp_ms: now_unix_ms(),
                        lang: self.lang.clone(),
                        raw_commit: front.raw_commit.clone(),
                        after_correction: front.after_correction.clone(),
                        after_polish: front.after_polish.clone(),
                        injected_text: partial_inserted,
                        edits: front.edits.clone(),
                        injection_mode: "streaming_keystroke".to_owned(),
                        injection_succeeded: false,
                        injection_error: Some(err_msg.clone()),
                        lexicon_version: self.lexicon_version.clone(),
                    };
                    self.record_audit(record);
                    self.last_error = Some(err_msg.clone());
                    summary.failed_error = Some(err_msg);
                    // 若此前已插入部分原文而最终替换失败，保留既有原文不强改，避免重复插入整句
                    if had_partial {
                        let _ = queue.pop_next();
                    }
                    break;
                }
            }
        }

        summary.remaining = queue.len();
        summary
    }

    /// 尝试按 FIFO 顺序将队列中的所有已定稿（且已纠错润色）文本送入目标应用（剪贴板粘贴模式 / 手动重试 / 兼容测试）。
    pub fn drain_queue(&mut self, queue: &mut PendingCommitQueue) -> DrainSummary {
        let mut summary = DrainSummary::default();
        let mode_label = match self.injection_cfg.mode {
            InjectionMode::Keystroke => "keystroke",
            InjectionMode::ClipboardPaste => "clipboard_paste",
        };

        while let Some(front) = queue.peek_next_mut() {
            let mut text_to_inject = front.after_polish.clone();
            if self.hook_enabled
                && !self.hook_path.trim().is_empty()
                && let Ok(rewritten) = run_transcription_hook(
                    self.hook_path.trim(),
                    &text_to_inject,
                    Duration::from_secs(3),
                )
            {
                text_to_inject = rewritten;
            }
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
        let saved = if self.history_enabled
            && let Some(store) = self.audit_store.as_mut()
        {
            store.append(record.clone()).unwrap_or(record)
        } else {
            record
        };
        self.audit_records.push(saved);
        if self.audit_records.len() > MAX_IN_MEMORY_AUDIT_RECORDS {
            let drain = self.audit_records.len() - MAX_IN_MEMORY_AUDIT_RECORDS;
            self.audit_records.drain(..drain);
        }
    }
}

/// 计算流式 partial 的稳定可落字前缀（P5 不稳定尾部暂缓落字，纯函数便于单测）：
/// - 若已静止定格或短于 3 字，直接全量输出；
/// - 否则取 `max(与上一次 partial 的公共前缀, 当前长度 - UNSTABLE_TAIL_CHARS)`，
///   既保证新话稳定生长，又避免末尾 1–2 个声学摇摆字反复打了又删。
pub fn compute_stable_partial_prefix(
    prev_raw: &str,
    cur_raw: &str,
    tail_stabilized: bool,
) -> String {
    let cur_chars: Vec<char> = cur_raw.chars().collect();
    if tail_stabilized || cur_chars.len() <= UNSTABLE_TAIL_CHARS {
        return cur_raw.to_owned();
    }
    let prev_chars: Vec<char> = prev_raw.chars().collect();
    let lcp = prev_chars
        .iter()
        .zip(cur_chars.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let holdback_len = cur_chars.len().saturating_sub(UNSTABLE_TAIL_CHARS);
    let keep = lcp.max(holdback_len).min(cur_chars.len());
    cur_chars[..keep].iter().collect()
}

/// 执行用户本地转写脚本（spec §7.4 transcription hook）：stdin 传入文本、stdout 读回，超时或失败回退原文。
pub fn run_transcription_hook(
    script_path: &str,
    text: &str,
    timeout: Duration,
) -> Result<String, String> {
    let mut child = Command::new(script_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动脚本失败：{e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(format!("脚本退出码异常：{status}"));
                }
                let mut buf = String::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let _ = stdout.read_to_string(&mut buf);
                }
                let trimmed = buf.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    return Err("脚本返回空文本，已回退原文".into());
                }
                return Ok(trimmed.to_owned());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("脚本执行超时，已回退原文".into());
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("等待脚本状态失败：{e}")),
        }
    }
}
