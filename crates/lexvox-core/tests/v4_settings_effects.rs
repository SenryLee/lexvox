use lexvox_asr::{AsrError, AsrEvent, AsrModel, AsrSession, SAMPLE_RATE, SessionOptions, Word};
use lexvox_audio::{
    AudioFrame, FRAME_SAMPLES, MemoryAudioSource, TARGET_SAMPLE_RATE,
};
use lexvox_core::{
    DictationCoordinator, FinalizeReason, InjectionDispatcher, PipelineConfig, PipelineRuntime,
    RuntimeServices, StepOutcome, run_transcription_hook,
};
use lexvox_hotkey::{
    ActivationMode, HotkeyController, PipelineBusyState, ProbeVerdict, RawKeyEvent, TriggerAction,
    TriggerConfig, TriggerKey, TriggerStateMachine,
};
use lexvox_inject::{InjectionConfig, InjectionMode, MockInjector};
use lexvox_lexicon::PostProcessor;
use lexvox_models::{ModelSlot, Package};
use lexvox_store::{
    AudioCacheStore, CacheConfig, LexiconConfig, StoreDirs, UserLexiconEntry,
};
use std::{
    f32::consts::TAU,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

#[derive(Clone, Debug)]
struct ObservedSession {
    lang: String,
    low_cpu: bool,
}

struct ObservingAsrModel {
    commit_text: String,
    observed: Arc<Mutex<Vec<ObservedSession>>>,
}

impl ObservingAsrModel {
    fn new(commit_text: impl Into<String>) -> Self {
        Self {
            commit_text: commit_text.into(),
            observed: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl AsrModel for ObservingAsrModel {
    fn engine_name(&self) -> &'static str {
        "mock-v4"
    }

    fn languages(&self) -> Vec<String> {
        vec!["zh-Hans".into(), "zh-Hant".into(), "en".into()]
    }

    fn chunk_ms(&self) -> u32 {
        640
    }

    fn create_session<'a>(
        &'a self,
        lang: &str,
        options: SessionOptions,
    ) -> Result<Box<dyn AsrSession + 'a>, AsrError> {
        self.observed.lock().unwrap().push(ObservedSession {
            lang: lang.to_owned(),
            low_cpu: options.low_cpu,
        });
        Ok(Box::new(SimpleSession {
            lang: lang.to_owned(),
            commit_text: self.commit_text.clone(),
            samples: 0,
        }))
    }
}

struct SimpleSession {
    lang: String,
    commit_text: String,
    samples: usize,
}

impl AsrSession for SimpleSession {
    fn lang(&self) -> &str {
        &self.lang
    }

    fn push(&mut self, samples: &[f32]) -> Vec<AsrEvent> {
        self.samples += samples.len();
        vec![AsrEvent::Partial {
            open: vec![],
            tail: vec![Word {
                text: "测试".into(),
                start: 0.0,
                end: self.samples as f32 / SAMPLE_RATE as f32,
                join: true,
            }],
        }]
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

fn voiced_frame(seq: u64) -> AudioFrame {
    let samples: Vec<f32> = (0..FRAME_SAMPLES)
        .map(|i| ((i as f32 / TARGET_SAMPLE_RATE as f32) * 320.0 * TAU).sin() * 0.25)
        .collect();
    AudioFrame::new(samples, seq)
}

#[test]
fn trigger_mode_switch_changes_state_machine_behavior_immediately() {
    let key = TriggerKey::platform_default();
    let mut sm = TriggerStateMachine::new(TriggerConfig::default());

    // 1. 默认 HoldOrToggle：短按 100ms 松开进入锁定，不停止
    assert_eq!(
        sm.on_event(
            RawKeyEvent::TriggerDown { key, at_ms: 100 },
            PipelineBusyState::Idle
        ),
        Some(TriggerAction::StartListening)
    );
    assert_eq!(
        sm.on_event(
            RawKeyEvent::TriggerUp { key, at_ms: 200 },
            PipelineBusyState::Listening
        ),
        None
    );
    assert!(sm.is_toggle_locked());
    sm.reset_to_idle(300);

    // 2. 切换为 PushToTalk：同样短按 100ms 松开（过 50ms 宽限期）立即停录
    sm.set_config(TriggerConfig {
        mode: ActivationMode::PushToTalk,
        ..TriggerConfig::default()
    });
    assert_eq!(
        sm.on_event(
            RawKeyEvent::TriggerDown { key, at_ms: 500 },
            PipelineBusyState::Idle
        ),
        Some(TriggerAction::StartListening)
    );
    assert_eq!(
        sm.on_event(
            RawKeyEvent::TriggerUp { key, at_ms: 600 },
            PipelineBusyState::Listening
        ),
        None
    );
    assert_eq!(
        sm.poll(660, PipelineBusyState::Listening),
        Some(TriggerAction::StopListening)
    );
    sm.reset_to_idle(700);

    // 3. 切换为 Toggle：长按 600ms 松开也不停止，必须再按一次停止
    sm.set_config(TriggerConfig {
        mode: ActivationMode::Toggle,
        ..TriggerConfig::default()
    });
    assert_eq!(
        sm.on_event(
            RawKeyEvent::TriggerDown { key, at_ms: 900 },
            PipelineBusyState::Idle
        ),
        Some(TriggerAction::StartListening)
    );
    assert_eq!(
        sm.on_event(
            RawKeyEvent::TriggerUp { key, at_ms: 1500 },
            PipelineBusyState::Listening
        ),
        None
    );
    assert_eq!(sm.poll(1700, PipelineBusyState::Listening), None);
    assert_eq!(
        sm.on_event(
            RawKeyEvent::TriggerDown { key, at_ms: 1800 },
            PipelineBusyState::Listening
        ),
        Some(TriggerAction::StopListening)
    );
}

#[test]
fn duration_soft_limit_and_auto_continue_changes_affect_segmenter() {
    let model = ObservingAsrModel::new("自定义时长段");

    // 1. 自定义软上限 200ms + 自动续段
    let cfg_rollover = PipelineConfig {
        soft_limit_ms: 200,
        auto_continue_on_soft_limit: true,
        ..PipelineConfig::default()
    };
    let mut coord = DictationCoordinator::new(Some(&model), cfg_rollover);
    coord.start_listening(0).unwrap();
    let mut rolled = false;
    for seq in 1..=20u64 {
        if let StepOutcome::RolledOver { new_segment_index } =
            coord.push_frame(&voiced_frame(seq), seq * 12)
        {
            assert_eq!(new_segment_index, 2);
            rolled = true;
            break;
        }
    }
    assert!(rolled, "设置软上限 200ms 且自动续段时应触发续段");

    // 2. 自定义软上限 200ms + 到时停录（auto_continue = false）
    let cfg_stop = PipelineConfig {
        soft_limit_ms: 200,
        auto_continue_on_soft_limit: false,
        ..PipelineConfig::default()
    };
    let mut coord_stop = DictationCoordinator::new(Some(&model), cfg_stop);
    coord_stop.start_listening(0).unwrap();
    let mut stopped = false;
    for seq in 1..=20u64 {
        if coord_stop.push_frame(&voiced_frame(seq), seq * 12) == StepOutcome::Stopped {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "关闭自动续段时到达自定义软上限应立即停录");
    assert_eq!(coord_stop.queue().len(), 1);
}

#[test]
fn lexicon_term_toggle_changes_next_utterance_correction() {
    let raw = "本次合同需要发锤合规审核。";
    let enabled_entry = UserLexiconEntry::new_term("法锤合规")
        .with_weight(2.5)
        .with_enabled(true);
    let disabled_entry = UserLexiconEntry::new_term("法锤合规")
        .with_weight(2.5)
        .with_enabled(false);

    // 启用词条 -> 纠错生效
    let proc_on = PostProcessor::with_builtin(vec![enabled_entry], vec![], LexiconConfig::default());
    let res_on = proc_on.process(raw);
    assert!(
        res_on.after_polish.contains("法锤合规"),
        "启用自定义词条后下一句应纠错为「法锤合规」，实际：{}",
        res_on.after_polish
    );

    // 停用词条 -> 不再按该词条替换
    let proc_off =
        PostProcessor::with_builtin(vec![disabled_entry], vec![], LexiconConfig::default());
    let res_off = proc_off.process(raw);
    assert!(
        !res_off.after_polish.contains("法锤合规"),
        "停用自定义词条后不应替换，实际：{}",
        res_off.after_polish
    );
}

#[test]
fn injection_mode_lang_and_low_cpu_settings_propagate_to_engine_and_injector() {
    let model = ObservingAsrModel::new("测试句。");

    // 1. 验证 low_cpu 与 default_lang 透传至 AsrModel::create_session
    let cfg_fast_hant = PipelineConfig {
        lang: "zh-Hant".into(),
        low_cpu: false,
        ..PipelineConfig::default()
    };
    let mut coord = DictationCoordinator::new(Some(&model), cfg_fast_hant);
    coord.start_listening(0).unwrap();
    coord.push_frame(&voiced_frame(1), 12);
    coord.stop_listening(FinalizeReason::ManualStop, 50);

    let obs = model.observed.lock().unwrap();
    assert_eq!(obs.len(), 1);
    assert_eq!(obs[0].lang, "zh-Hant");
    assert!(!obs[0].low_cpu);
    drop(obs);

    // 2. 验证上屏方式在 Keystroke 与 ClipboardPaste 间热切换并真实选择对应模式
    let mock = Arc::new(MockInjector::new());
    let mut disp = InjectionDispatcher::new(
        Arc::clone(&mock) as Arc<dyn lexvox_inject::TextInjector>,
        InjectionConfig {
            mode: InjectionMode::Keystroke,
            ..InjectionConfig::default()
        },
        "zh-Hant",
        "v4-test",
    );
    disp.drain_queue(coord.queue_mut());

    // 切换为剪贴板备选模式后再消费新一句
    disp.set_injection_config(InjectionConfig {
        mode: InjectionMode::ClipboardPaste,
        restore_clipboard: true,
        fallback_to_clipboard_on_no_permission: true,
    });
    let mut q2 = lexvox_core::PendingCommitQueue::new();
    q2.enqueue(1, "第二句。".into(), vec![], FinalizeReason::ManualStop, 100);
    disp.drain_queue(&mut q2);

    assert_eq!(
        mock.injected_records(),
        vec![
            ("测试句。".to_owned(), InjectionMode::Keystroke),
            ("第二句。".to_owned(), InjectionMode::ClipboardPaste),
        ]
    );
}

#[test]
fn runtime_probe_and_audio_cache_and_hook_work_end_to_end() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let dirs = StoreDirs::new(tmp.path());
    dirs.ensure_all().unwrap();

    // 1. 构造带有有效录音缓存与模拟模型的 PipelineRuntime
    let slot: Arc<ModelSlot<Arc<dyn AsrModel>>> = Arc::new(ModelSlot::new());
    // 直接使用真实 ModelSlot 验证空槽下探测不依赖模型；并顺带验证键盘探测通过与 FnLock 识别
    let hotkey = HotkeyController::simulated_only(TriggerKey::MacFn, "v4 探测测试");
    let source_factory = Box::new(|| {
        let samples = vec![0.1_f32; 1600];
        Box::new(MemoryAudioSource::new("mem", samples)) as Box<dyn lexvox_audio::AudioSource>
    });
    let services = RuntimeServices {
        store_dirs: Some(dirs.clone()),
        cache_config: CacheConfig {
            enabled: true,
            ..CacheConfig::default()
        },
        ..RuntimeServices::default()
    };
    let handle = PipelineRuntime::spawn_with_services(
        Arc::clone(&slot),
        source_factory,
        hotkey,
        TriggerConfig::default(),
        PipelineConfig::default(),
        services,
        |_| {},
    )
    .expect("启动运行时");

    // 键盘探测：发送 F1 应识别为疑似 Fn 锁定并推荐备用键
    handle.start_keyboard_probe(TriggerKey::MacFn, TriggerKey::MacOptionSpace, 3000);
    thread::sleep(Duration::from_millis(60));
    handle
        .simulator()
        .send_raw(RawKeyEvent::FunctionKeyObserved { f_num: 1, at_ms: 10 });
    let mut verdict = None;
    for _ in 0..40 {
        thread::sleep(Duration::from_millis(25));
        let snap = handle.snapshot();
        if matches!(snap.probe_verdict, Some(ProbeVerdict::FnLockSuspected { .. })) {
            verdict = snap.probe_verdict;
            break;
        }
    }
    assert!(matches!(
        verdict,
        Some(ProbeVerdict::FnLockSuspected {
            fallback: TriggerKey::MacOptionSpace
        })
    ));

    // 确认关闭缓存时目录中无文件
    let cache_store = AudioCacheStore::from_config(&dirs, &CacheConfig::default());
    assert_eq!(cache_store.usage().file_count, 0);
    handle.shutdown();

    // 2. 验证 transcription hook（Unix 用 /bin/cat 透传，失败路径安全回退）
    #[cfg(unix)]
    {
        let ok = run_transcription_hook("/bin/cat", "民法典第三百五十六条", Duration::from_secs(2))
            .expect("/bin/cat 应原样返回文本");
        assert_eq!(ok, "民法典第三百五十六条");
    }
    let bad = run_transcription_hook("/nonexistent/lexvox-hook", "原文", Duration::from_millis(200));
    assert!(bad.is_err(), "不存在的脚本路径必须返回错误以回退原文");
}

#[test]
fn model_slot_failed_switch_preserves_existing_active_model() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let dir_a = tmp.path().join("pkg-a");
    let dir_b = tmp.path().join("pkg-b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    let make_pkg = |dir: &std::path::Path, id: &str, name: &str| {
        let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        std::fs::write(dir.join("m.tzf.gz"), b"").unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{
                    "id": "{id}",
                    "display_name": "{name}",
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
    };
    make_pkg(&dir_a, "model-a", "模型 A");
    make_pkg(&dir_b, "model-b", "模型 B");

    let mut scanner = lexvox_models::Scanner::new(lexvox_models::ModelDirs {
        builtin: tmp.path().join("builtin-empty"),
        user: tmp.path().to_path_buf(),
    });
    let rows = scanner.rescan();
    let pkg_a: Package = rows
        .iter()
        .find_map(|r| match &r.status {
            lexvox_models::Status::Ready(p) if p.id == "model-a" => Some(p.clone()),
            _ => None,
        })
        .expect("model-a 应校验通过");
    let pkg_b: Package = rows
        .iter()
        .find_map(|r| match &r.status {
            lexvox_models::Status::Ready(p) if p.id == "model-b" => Some(p.clone()),
            _ => None,
        })
        .expect("model-b 应校验通过");

    let slot: ModelSlot<String> = ModelSlot::new();
    slot.switch(&pkg_a, |_| Some("model-a-handle".into()), |_, _, _| true)
        .unwrap()
        .join()
        .unwrap()
        .expect("首次启用 A 应成功");
    assert_eq!(slot.current().unwrap().package.id, "model-a");

    // 切换到 B 时冒烟失败 -> 回滚并保留 A 不变
    let res = slot
        .switch(&pkg_b, |_| Some("model-b-handle".into()), |_, _, _| false)
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(res, Err(lexvox_models::Reason::SmokeFailed));
    assert_eq!(slot.current().unwrap().package.id, "model-a");
    assert_eq!(slot.current().unwrap().model, "model-a-handle");
}
