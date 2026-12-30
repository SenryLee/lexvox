use lexvox_asr::{AsrError, AsrEvent, AsrModel, AsrSession, SAMPLE_RATE, SessionOptions, Word};
use lexvox_audio::{AudioFrame, FRAME_SAMPLES, MemoryAudioSource, TARGET_SAMPLE_RATE};
use lexvox_core::{
    DictationCoordinator, FinalizeReason, InjectionDispatcher, PipelineConfig, PipelinePhase,
    PipelineRuntime, RuntimeServices,
};
use lexvox_hotkey::{HotkeyController, RawKeyEvent, TriggerConfig, TriggerKey};
use lexvox_inject::{InjectionConfig, InjectionMode, MockInjector, TargetAppInfo};
use lexvox_lexicon::PostProcessor;
use lexvox_models::{ModelDirs, ModelSlot, Scanner, Status};
use lexvox_store::LexiconConfig;
use std::{
    f32::consts::TAU,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

/// 可脚本化的流式 ASR 假模型：按帧逐步输出 partial（包含增量生长与句中修订），最后定稿触发纠错。
struct ScriptedStreamingModel {
    partials: Vec<String>,
    commit_text: String,
}

impl AsrModel for ScriptedStreamingModel {
    fn engine_name(&self) -> &'static str {
        "mock-streaming"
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
        Ok(Box::new(ScriptedStreamingSession {
            lang: lang.to_owned(),
            partials: self.partials.clone(),
            commit_text: self.commit_text.clone(),
            step: 0,
            samples: 0,
        }))
    }
}

struct ScriptedStreamingSession {
    lang: String,
    partials: Vec<String>,
    commit_text: String,
    step: usize,
    samples: usize,
}

impl AsrSession for ScriptedStreamingSession {
    fn lang(&self) -> &str {
        &self.lang
    }

    fn push(&mut self, samples: &[f32]) -> Vec<AsrEvent> {
        self.samples += samples.len();
        if self.step < self.partials.len() {
            let text = self.partials[self.step].clone();
            self.step += 1;
            vec![AsrEvent::Partial {
                open: vec![],
                tail: vec![Word {
                    text,
                    start: 0.0,
                    end: self.samples as f32 / SAMPLE_RATE as f32,
                    join: true,
                }],
            }]
        } else {
            vec![]
        }
    }

    fn finish(&mut self) -> Vec<AsrEvent> {
        vec![AsrEvent::Commit(vec![Word {
            text: self.commit_text.clone(),
            start: 0.0,
            end: self.samples as f32 / SAMPLE_RATE as f32,
            join: true,
        }])]
    }

    fn set_context_phrases(&mut self, _phrases: &[&str], _score: f32) {}
}

fn speech_frame(seq: u64) -> AudioFrame {
    let samples: Vec<f32> = (0..FRAME_SAMPLES)
        .map(|i| ((i as f32 / TARGET_SAMPLE_RATE as f32) * 320.0 * TAU).sin() * 0.25)
        .collect();
    AudioFrame::new(samples, seq)
}

fn textedit_target() -> TargetAppInfo {
    TargetAppInfo {
        pid: 4242,
        bundle_id: "com.apple.TextEdit".into(),
        app_name: "文本编辑".into(),
        element_role: "AXTextArea".into(),
        is_secure_field: false,
        is_terminal: false,
        selected_range: Some((0, 0)),
        caret_rect: None,
    }
}

#[test]
fn streaming_direct_injection_grows_revises_and_corrects_in_place_preserving_surrounding_text() {
    let model = ScriptedStreamingModel {
        partials: vec![
            "根据民法".into(),
            "根据民法典第356条赠予".into(),
            "根据民法典第356条或者赠予的财产".into(),
        ],
        commit_text: "根据民法典第356条或者赠予的财产".into(),
    };
    let processor = Arc::new(PostProcessor::with_builtin(
        vec![],
        vec![],
        LexiconConfig::default(),
    ));
    let mut coord = DictationCoordinator::new(Some(&model), PipelineConfig::default())
        .with_post_processor(processor);

    // 虚拟 TextEdit 文档：光标位于「前文。」与「后文。」正中间
    let injector = Arc::new(MockInjector::with_virtual_document(
        "前文。",
        "后文。",
        textedit_target(),
    ));
    let mut dispatcher = InjectionDispatcher::new(
        injector.clone(),
        InjectionConfig {
            mode: InjectionMode::Keystroke,
            ..InjectionConfig::default()
        },
        "zh-Hans",
        "test",
    );

    dispatcher
        .begin_streaming_session()
        .expect("普通文本编辑区应允许启动流式会话");
    coord.start_listening(0).expect("开始聆听");

    // 帧 1: partial = "根据民法" -> 纯追加 4 字
    let _ = coord.push_frame(&speech_frame(1), 20);
    dispatcher
        .sync_streaming_partial(&coord.snapshot().preview_text)
        .unwrap();
    assert_eq!(injector.virtual_document_text(), "前文。根据民法后文。");

    // 帧 2: partial = "根据民法典第356条赠予" -> 续长，零退格
    let _ = coord.push_frame(&speech_frame(2), 40);
    dispatcher
        .sync_streaming_partial(&coord.snapshot().preview_text)
        .unwrap();
    assert_eq!(
        injector.virtual_document_text(),
        "前文。根据民法典第356条赠予后文。"
    );

    // 帧 3: partial = "根据民法典第356条或者赠予的财产" -> 仅删改区间尾部「赠予」(2字) 重打「或者赠予的财产」，不碰前文！
    let _ = coord.push_frame(&speech_frame(3), 60);
    dispatcher
        .sync_streaming_partial(&coord.snapshot().preview_text)
        .unwrap();
    assert_eq!(
        injector.virtual_document_text(),
        "前文。根据民法典第356条或者赠予的财产后文。"
    );

    // 定稿：法律词表将「第356条」还原为「第三百五十六条」、「赠予」规范为「赠与」，在区间内原位替换！
    coord.stop_listening(FinalizeReason::ManualStop, 100);
    let summary = dispatcher.finalize_streaming_commits(coord.queue_mut());
    assert_eq!(summary.injected, 1);
    assert!(summary.failed_error.is_none());
    assert_eq!(
        injector.virtual_document_text(),
        "前文。根据民法典第三百五十六条或者赠与的财产后文。",
        "定稿纠错必须在原位区间内完成，且前后文「前文。」「后文。」一个字都不能少或多"
    );
    assert!(
        dispatcher.streaming_revision_count() >= 2,
        "应记录增量修订与定稿原位替换次数"
    );
}

#[test]
fn streaming_aborts_safely_on_mid_session_window_switch_without_crosstalk() {
    let injector = Arc::new(MockInjector::with_virtual_document(
        "草稿：",
        "",
        textedit_target(),
    ));
    let mut dispatcher = InjectionDispatcher::new(
        injector.clone(),
        InjectionConfig::default(),
        "zh-Hans",
        "test",
    );

    dispatcher.begin_streaming_session().unwrap();
    dispatcher.sync_streaming_partial("正在听写").unwrap();
    assert_eq!(injector.virtual_document_text(), "草稿：正在听写");

    // 模拟用户中途切到另一个应用（如浏览器 pid=9999）
    injector.set_live_target(Some(TargetAppInfo {
        pid: 9999,
        bundle_id: "com.apple.Safari".into(),
        app_name: "Safari".into(),
        element_role: "AXTextField".into(),
        is_secure_field: false,
        is_terminal: false,
        selected_range: Some((0, 0)),
        caret_rect: None,
    }));

    // 后续 partial 到达时应立即安全收尾：不再发任何按键，保留原文档已插入文本，零串扰
    let before_ops = injector.diff_ops().len();
    dispatcher
        .sync_streaming_partial("正在听写并切到别的应用")
        .unwrap();
    assert_eq!(
        injector.diff_ops().len(),
        before_ops,
        "切窗后严禁继续向新窗口发送任何退格或文字"
    );
    assert_eq!(injector.virtual_document_text(), "草稿：正在听写");
    assert!(
        dispatcher
            .last_guard_notice()
            .is_some_and(|n| n.contains("切换") || n.contains("停止")),
        "应记录防串扰停手诊断说明"
    );
}

#[test]
fn streaming_rejects_password_field_and_terminal_with_clear_error() {
    let pw_target = TargetAppInfo {
        pid: 5000,
        bundle_id: "com.apple.loginwindow".into(),
        app_name: "系统密码框".into(),
        element_role: "AXTextField".into(),
        is_secure_field: true,
        is_terminal: false,
        selected_range: Some((0, 0)),
        caret_rect: None,
    };
    let pw_inj = Arc::new(MockInjector::with_virtual_document("", "", pw_target));
    let mut pw_disp =
        InjectionDispatcher::new(pw_inj, InjectionConfig::default(), "zh-Hans", "test");
    let pw_err = pw_disp
        .begin_streaming_session()
        .expect_err("密码框必须拒绝流式直入");
    assert!(pw_err.to_string().contains("密码框"));

    let term_target = TargetAppInfo {
        pid: 5001,
        bundle_id: "com.apple.Terminal".into(),
        app_name: "终端".into(),
        element_role: "AXTextArea".into(),
        is_secure_field: false,
        is_terminal: true,
        selected_range: Some((0, 0)),
        caret_rect: None,
    };
    let term_inj = Arc::new(MockInjector::with_virtual_document("", "", term_target));
    let mut term_disp =
        InjectionDispatcher::new(term_inj, InjectionConfig::default(), "zh-Hans", "test");
    let term_err = term_disp
        .begin_streaming_session()
        .expect_err("终端窗口必须明确提示不适配流式修订");
    assert!(term_err.to_string().contains("终端"));
}

#[test]
fn runtime_waits_for_cold_model_load_and_dismiss_error_resets_to_idle() {
    let tmp = tempfile::tempdir().expect("创建临时模型目录");
    let pkg_dir = tmp.path().join("tinyasr-zh");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    std::fs::write(pkg_dir.join("m.tzf.gz"), b"").unwrap();
    std::fs::write(
        pkg_dir.join("manifest.json"),
        format!(
            r#"{{
                "id": "tinyasr-zh",
                "display_name": "内置中文模型",
                "engine": "tinyasr",
                "engine_version_range": ">=10.0 <11.0",
                "languages": ["zh-Hans"],
                "default_lang": "zh-Hans",
                "files": [{{"path": "m.tzf.gz", "sha256": "{sha}", "size_bytes": 0}}],
                "license": {{"name": "Apache-2.0", "author": "t", "source_url": "https://example.com"}},
                "source": {{"url": "https://example.com", "revision": "abc"}}
            }}"#
        ),
    )
    .unwrap();
    let mut scanner = Scanner::new(ModelDirs {
        builtin: tmp.path().join("builtin-empty"),
        user: tmp.path().to_path_buf(),
    });
    let pkg = scanner
        .rescan()
        .into_iter()
        .find_map(|r| match r.status {
            Status::Ready(p) => Some(p),
            _ => None,
        })
        .expect("临时模型包应通过校验");

    let slot: Arc<ModelSlot<Arc<dyn AsrModel>>> = Arc::new(ModelSlot::new());
    let slot_bg = Arc::clone(&slot);

    let handle = PipelineRuntime::spawn_with_services(
        Arc::clone(&slot),
        Box::new(|| {
            Box::new(MemoryAudioSource::new("mem", vec![0.1; 3200]))
                as Box<dyn lexvox_audio::AudioSource>
        }),
        HotkeyController::simulated_only(TriggerKey::MacFn, "v5 冷启动测试"),
        TriggerConfig::default(),
        PipelineConfig::default(),
        RuntimeServices::default(),
        |_| {},
    )
    .expect("启动管线运行时");

    // 1. 模拟冷启动模型正在加载，同时用户立刻按下快捷键 -> 运行时应等待加载完成而非误报「请放置模型包」
    handle.set_model_loading_status(true, None);
    let sim = handle.simulator();
    let loader_thread = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        let model: Arc<dyn AsrModel> = Arc::new(ScriptedStreamingModel {
            partials: vec!["你好".into()],
            commit_text: "你好".into(),
        });
        slot_bg
            .switch_detailed(&pkg, move |_| Ok(model), |_, _, _| Ok(()))
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
    });

    sim.send_raw(RawKeyEvent::TriggerDown {
        key: TriggerKey::MacFn,
        at_ms: 10,
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut succeeded = false;
    while Instant::now() < deadline {
        let snap = handle.snapshot();
        if snap.error_message.is_none()
            && (snap.phase == PipelinePhase::Listening
                || (snap.phase == PipelinePhase::Done && snap.latest_committed_text == "你好"))
        {
            succeeded = true;
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    loader_thread.join().unwrap();
    assert!(
        succeeded,
        "冷启动加载期内按下快捷键应自动等待模型就绪并进入聆听或完成定稿，而非弹出误报，当前状态：{:?}",
        handle.snapshot()
    );
    sim.send_raw(RawKeyEvent::TriggerUp {
        key: TriggerKey::MacFn,
        at_ms: 400,
    });

    // 2. 验证模型彻底缺失时出错展示具体文件名，并可经 dismiss_error 一键回到待机
    let empty_slot: Arc<ModelSlot<Arc<dyn AsrModel>>> = Arc::new(ModelSlot::new());
    let err_handle = PipelineRuntime::spawn_with_services(
        empty_slot,
        Box::new(|| {
            Box::new(MemoryAudioSource::new("mem", vec![0.0; 800]))
                as Box<dyn lexvox_audio::AudioSource>
        }),
        HotkeyController::simulated_only(TriggerKey::MacFn, "v5 错态测试"),
        TriggerConfig::default(),
        PipelineConfig::default(),
        RuntimeServices::default(),
        |_| {},
    )
    .expect("启动无模型管线运行时");
    err_handle.set_model_loading_status(false, Some("校验和失败：model.bin 哈希不匹配".into()));
    thread::sleep(Duration::from_millis(40));
    err_handle.simulator().send_raw(RawKeyEvent::TriggerDown {
        key: TriggerKey::MacFn,
        at_ms: 10,
    });
    let wait_err = Instant::now() + Duration::from_secs(2);
    while Instant::now() < wait_err && err_handle.snapshot().phase != PipelinePhase::Error {
        thread::sleep(Duration::from_millis(15));
    }
    let err_snap = err_handle.snapshot();
    assert_eq!(err_snap.phase, PipelinePhase::Error);
    assert!(
        err_snap
            .error_message
            .as_deref()
            .is_some_and(|m| m.contains("model.bin")),
        "浮窗错误必须展示具体失败步骤与文件名，实际：{:?}",
        err_snap.error_message
    );

    err_handle.dismiss_error();
    let wait_idle = Instant::now() + Duration::from_secs(2);
    while Instant::now() < wait_idle && err_handle.snapshot().phase != PipelinePhase::Idle {
        thread::sleep(Duration::from_millis(15));
    }
    let after_dismiss = err_handle.snapshot();
    assert_eq!(after_dismiss.phase, PipelinePhase::Idle);
    assert!(after_dismiss.error_message.is_none());

    handle.shutdown();
    err_handle.shutdown();
}

#[test]
fn p5_stable_partial_prefix_and_idle_backoff_behave_as_specified() {
    use lexvox_core::{compute_idle_wait_ms, compute_stable_partial_prefix};

    // 1. 不稳定尾部暂缓：刚新长出的末尾 2 字暂缓落键，连续一致后立即释放，定格后全量释放
    assert_eq!(
        compute_stable_partial_prefix("根据民法", "根据民法典第", false),
        "根据民法"
    );
    assert_eq!(
        compute_stable_partial_prefix("根据民法典第", "根据民法典第三百五", false),
        "根据民法典第三"
    );
    assert_eq!(
        compute_stable_partial_prefix("根据民法典第三百五", "根据民法典第三百五", true),
        "根据民法典第三百五"
    );

    // 2. 闲置退避：活跃/探测期保持 20ms，深度闲置平滑退避到 1000ms（50Hz -> 1Hz）
    assert_eq!(compute_idle_wait_ms(true, 100), 20);
    assert_eq!(compute_idle_wait_ms(false, 0), 20);
    assert_eq!(compute_idle_wait_ms(false, 25), 100);
    assert_eq!(compute_idle_wait_ms(false, 45), 300);
    assert_eq!(compute_idle_wait_ms(false, 80), 1_000);
}
