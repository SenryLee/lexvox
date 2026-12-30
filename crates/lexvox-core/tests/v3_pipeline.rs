use lexvox_asr::{AsrError, AsrEvent, AsrModel, AsrSession, SAMPLE_RATE, SessionOptions, Word};
use lexvox_audio::{AudioFrame, FRAME_SAMPLES, TARGET_SAMPLE_RATE};
use lexvox_core::{
    DictationCoordinator, FinalizeReason, InjectionDispatcher, PipelineConfig,
};
use lexvox_inject::{InjectError, InjectionConfig, InjectionMode, MockInjector};
use lexvox_lexicon::{MAX_TINYASR_BIAS_PHRASES, PostProcessor};
use lexvox_store::{AuditHistoryStore, EditKind, LexiconConfig, UserLexiconEntry};
use std::{
    f32::consts::TAU,
    sync::{Arc, Mutex},
};

type BiasLog = Arc<Mutex<Vec<(Vec<String>, f32)>>>;

struct CapturingAsrModel {
    commit_text: String,
    captured_bias: BiasLog,
}

impl CapturingAsrModel {
    fn new(commit_text: impl Into<String>) -> Self {
        Self {
            commit_text: commit_text.into(),
            captured_bias: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl AsrModel for CapturingAsrModel {
    fn engine_name(&self) -> &'static str {
        "mock-v3"
    }

    fn languages(&self) -> Vec<String> {
        vec!["zh-Hans".into()]
    }

    fn chunk_ms(&self) -> u32 {
        640
    }

    fn create_session<'a>(
        &'a self,
        lang: &str,
        _options: SessionOptions,
    ) -> Result<Box<dyn AsrSession + 'a>, AsrError> {
        Ok(Box::new(CapturingAsrSession {
            lang: lang.to_owned(),
            commit_text: self.commit_text.clone(),
            captured_bias: Arc::clone(&self.captured_bias),
            pushed_samples: 0,
        }))
    }
}

struct CapturingAsrSession {
    lang: String,
    commit_text: String,
    captured_bias: BiasLog,
    pushed_samples: usize,
}

impl AsrSession for CapturingAsrSession {
    fn lang(&self) -> &str {
        &self.lang
    }

    fn push(&mut self, samples: &[f32]) -> Vec<AsrEvent> {
        self.pushed_samples += samples.len();
        vec![AsrEvent::Partial {
            open: vec![],
            tail: vec![Word {
                text: "预览中".into(),
                start: 0.0,
                end: self.pushed_samples as f32 / SAMPLE_RATE as f32,
                join: true,
            }],
        }]
    }

    fn finish(&mut self) -> Vec<AsrEvent> {
        vec![
            AsrEvent::Commit(vec![Word {
                text: self.commit_text.clone(),
                start: 0.0,
                end: self.pushed_samples as f32 / SAMPLE_RATE as f32,
                join: true,
            }]),
            // 紧随 Commit 的 Replace 事件（tinypar 重排），按 D4 不得触发重复入队或回改
            AsrEvent::Replace(vec![Word {
                text: "不应回改的替换稿".into(),
                start: 0.0,
                end: self.pushed_samples as f32 / SAMPLE_RATE as f32,
                join: true,
            }]),
        ]
    }

    fn set_context_phrases(&mut self, phrases: &[&str], score: f32) {
        self.captured_bias.lock().unwrap().push((
            phrases.iter().map(|s| (*s).to_owned()).collect(),
            score,
        ));
    }
}

fn voiced_frame(seq: u64) -> AudioFrame {
    let samples: Vec<f32> = (0..FRAME_SAMPLES)
        .map(|i| ((i as f32 / TARGET_SAMPLE_RATE as f32) * 300.0 * TAU).sin() * 0.25)
        .collect();
    AudioFrame::new(samples, seq)
}

#[test]
fn v3_pipeline_feeds_32_bias_phrases_corrects_polishes_injects_and_persists_four_audit_texts() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let raw_v2_sample = "根据《中华人民共和国民法典》第356条的规定，建设用地使用权转让、互换、出资或者赠予的，附着于该土地上的建筑物应当一并处分。";

    let model = CapturingAsrModel::new(raw_v2_sample);
    let user_term = UserLexiconEntry::new_term("表见代理").with_weight(2.0);
    let processor = Arc::new(PostProcessor::with_builtin(
        vec![user_term],
        vec![],
        LexiconConfig::default(),
    ));

    let mut coord =
        DictationCoordinator::new(Some(&model), PipelineConfig::default()).with_post_processor(Arc::clone(&processor));
    coord.start_listening(0).expect("启动聆听");

    // 1. 核验第①层 32 短语偏置已按 spec §6.4 送入会话
    let bias_calls = model.captured_bias.lock().unwrap();
    assert_eq!(bias_calls.len(), 1);
    let (phrases, score) = &bias_calls[0];
    assert_eq!(phrases.len(), MAX_TINYASR_BIAS_PHRASES);
    assert_eq!(phrases[0], "表见代理");
    assert!(*score > 0.0);
    drop(bias_calls);
    assert_eq!(coord.snapshot().active_bias_phrase_count, 32);

    // 2. 喂入语音帧 -> 停录定稿（含紧随的 Replace 事件，验证 D4 截获不重复入队）
    for seq in 1..=10u64 {
        coord.push_frame(&voiced_frame(seq), seq * 12);
    }
    coord.stop_listening(FinalizeReason::ManualStop, 200);
    assert_eq!(coord.queue().len(), 1, "Replace 事件不得重复入队");

    // 3. 经 InjectionDispatcher + MockInjector 消费队列并落地四文本审计
    let mock = Arc::new(MockInjector::new());
    let audit_path = tmp.path().join("audit-history.jsonl");
    let audit_store = AuditHistoryStore::open(&audit_path, 100).unwrap();
    let mut disp = InjectionDispatcher::new(
        Arc::clone(&mock) as Arc<dyn lexvox_inject::TextInjector>,
        InjectionConfig::default(),
        "zh-Hans",
        processor.lexicon_version(),
    )
    .with_audit_store(audit_store);

    let summary = disp.drain_queue(coord.queue_mut());
    assert_eq!(summary.injected, 1);
    assert_eq!(summary.remaining, 0);
    assert!(summary.failed_error.is_none());

    let expected_final = "根据《中华人民共和国民法典》第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。";
    assert_eq!(mock.injected_texts(), vec![expected_final]);

    // 4. 重开审计历史文件校验四文本完整落盘
    let reopened = AuditHistoryStore::open(&audit_path, 100).unwrap();
    assert_eq!(reopened.records().len(), 1);
    let rec = &reopened.records()[0];
    assert_eq!(rec.raw_commit, raw_v2_sample);
    assert!(rec.after_correction.contains("赠与") && rec.after_correction.contains("第356条"));
    assert_eq!(rec.after_polish, expected_final);
    assert_eq!(rec.injected_text, expected_final);
    assert!(rec.injection_succeeded);
    assert!(rec.edits.iter().any(|e| e.kind == EditKind::StatutoryCanon));
    assert!(rec.edits.iter().any(|e| e.kind == EditKind::NumberFormat));
}

#[test]
fn injection_queue_retains_failed_item_in_fifo_order_and_succeeds_on_retry() {
    let mut queue = lexvox_core::PendingCommitQueue::new();
    queue.enqueue(
        1,
        "第一句定稿。".into(),
        vec![],
        FinalizeReason::SilenceFallback { silence_ms: 1600 },
        100,
    );
    queue.enqueue(
        1,
        "第二句定稿。".into(),
        vec![],
        FinalizeReason::ManualStop,
        200,
    );

    let mock = Arc::new(MockInjector::new());
    mock.fail_next(
        1,
        InjectError::AccessibilityPermissionDenied {
            copied_to_clipboard: true,
            guidance: "请开启辅助功能权限后重试".into(),
        },
    );

    let mut disp = InjectionDispatcher::new(
        Arc::clone(&mock) as Arc<dyn lexvox_inject::TextInjector>,
        InjectionConfig::default(),
        "zh-Hans",
        "chinese-legal-terms@37352d17",
    );

    // 首次消费失败：队头保留、队列长度不变、第二句不得插队、记录失败审计
    let first_try = disp.drain_queue(&mut queue);
    assert_eq!(first_try.injected, 0);
    assert_eq!(first_try.remaining, 2);
    assert!(
        first_try
            .failed_error
            .as_deref()
            .unwrap_or_default()
            .contains("辅助功能权限")
    );
    assert!(mock.injected_texts().is_empty());
    assert_eq!(queue.peek_next().unwrap().text, "第一句定稿。");
    assert_eq!(queue.peek_next().unwrap().attempts, 1);
    assert!(queue.peek_next().unwrap().last_error.is_some());
    assert_eq!(disp.audit_records().len(), 1);
    assert!(!disp.audit_records()[0].injection_succeeded);
    assert!(disp.audit_records()[0].injected_text.is_empty());

    // 切换为剪贴板备选模式后重试：两句按严格 FIFO 顺序全部成功上屏
    disp.set_injection_config(InjectionConfig {
        mode: InjectionMode::ClipboardPaste,
        restore_clipboard: true,
        fallback_to_clipboard_on_no_permission: true,
    });
    let retry = disp.drain_queue(&mut queue);
    assert_eq!(retry.injected, 2);
    assert_eq!(retry.remaining, 0);
    assert!(retry.failed_error.is_none());
    assert_eq!(
        mock.injected_records(),
        vec![
            ("第一句定稿。".to_owned(), InjectionMode::ClipboardPaste),
            ("第二句定稿。".to_owned(), InjectionMode::ClipboardPaste),
        ]
    );
    assert_eq!(disp.injected_count(), 2);
    assert_eq!(disp.latest_audit().unwrap().injection_mode, "clipboard_paste");
    assert!(disp.latest_audit().unwrap().injection_succeeded);
}
