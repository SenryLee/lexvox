use lexvox_asr::{AsrEvent, AsrModel, AsrSession, SessionOptions};
use lexvox_audio::{FailingAudioSource, MemoryAudioSource};
use lexvox_core::{PipelineConfig, PipelinePhase, PipelineRuntime, RuntimeServices};
use lexvox_hotkey::{HotkeyController, TriggerConfig, TriggerKey};
use lexvox_models::{ModelDirs, ModelSlot, Package, Scanner, Status};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

struct StubSession;
impl AsrSession for StubSession {
    fn lang(&self) -> &str {
        "zh-Hans"
    }
    fn push(&mut self, _samples: &[f32]) -> Vec<AsrEvent> {
        Vec::new()
    }
    fn finish(&mut self) -> Vec<AsrEvent> {
        Vec::new()
    }
    fn set_context_phrases(&mut self, _phrases: &[&str], _score: f32) {}
}

struct StubModel;
impl AsrModel for StubModel {
    fn engine_name(&self) -> &'static str {
        "stub"
    }
    fn languages(&self) -> Vec<String> {
        vec!["zh-Hans".to_owned()]
    }
    fn chunk_ms(&self) -> u32 {
        640
    }
    fn create_session(
        &self,
        _lang: &str,
        _opts: SessionOptions,
    ) -> Result<Box<dyn AsrSession + '_>, lexvox_asr::AsrError> {
        Ok(Box::new(StubSession))
    }
}

fn loaded_stub_slot() -> (tempfile::TempDir, Arc<ModelSlot<Arc<dyn AsrModel>>>) {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let pkg_dir = tmp.path().join("stub-zh");
    fs::create_dir_all(&pkg_dir).unwrap();
    // 空内容 SHA-256 = e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
    fs::write(pkg_dir.join("zh.tzf.gz"), b"").unwrap();
    fs::write(
        pkg_dir.join("manifest.json"),
        r#"{
            "id": "stub-zh",
            "display_name": "测试占位模型",
            "engine": "tinyasr",
            "engine_version_range": ">=10.0 <11.0",
            "languages": ["zh-Hans"],
            "default_lang": "zh-Hans",
            "files": [
                {"path": "zh.tzf.gz", "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "size_bytes": 0}
            ],
            "license": {"name": "Apache-2.0", "author": "test", "source_url": "https://example.com"},
            "source": {"url": "https://example.com", "revision": "test"}
        }"#,
    )
    .unwrap();
    let mut scanner = Scanner::new(ModelDirs {
        builtin: tmp.path().join("builtin-empty"),
        user: tmp.path().to_path_buf(),
    });
    let rows = scanner.rescan();
    let pkg: Package = rows
        .into_iter()
        .find_map(|r| match r.status {
            Status::Ready(p) if p.id == "stub-zh" => Some(p),
            _ => None,
        })
        .expect("stub-zh 夹具模型应校验通过");
    let slot: Arc<ModelSlot<Arc<dyn AsrModel>>> = Arc::new(ModelSlot::new());
    slot.switch(
        &pkg,
        |_| Some(Arc::new(StubModel) as Arc<dyn AsrModel>),
        |_, _, _| true,
    )
    .expect("发起 stub 模型切换")
    .join()
    .expect("等待 stub 模型切换")
    .expect("加载 stub 模型成功");
    (tmp, slot)
}

#[test]
fn synthetic_fn_self_test_drives_decoder_state_machine_and_starts_audio_source() {
    let (_tmp, slot) = loaded_stub_slot();

    let starts = Arc::new(AtomicUsize::new(0));
    let starts_bg = Arc::clone(&starts);
    let factory: lexvox_core::AudioSourceFactory = Box::new(move || {
        starts_bg.fetch_add(1, Ordering::SeqCst);
        let samples = vec![0.05_f32; 3_200];
        Box::new(MemoryAudioSource::new("合成自测麦克风", samples).with_paced(false))
    });

    let hotkey = HotkeyController::simulated_only(TriggerKey::MacFn, "合成自测集成");
    let (tx, rx) = mpsc::channel();
    let handle = PipelineRuntime::spawn_with_services(
        slot,
        factory,
        hotkey,
        TriggerConfig::default(),
        PipelineConfig::default(),
        RuntimeServices::default(),
        move |snap| {
            let _ = tx.send(snap);
        },
    )
    .expect("启动管线运行时");

    handle.run_synthetic_fn_self_test(true);

    let mut saw_self_test = false;
    let mut saw_listening_or_done = false;
    let mut saw_sm_transition = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if let Ok(snap) = rx.recv_timeout(Duration::from_millis(50)) {
            if let Some(st) = &snap.last_self_test {
                assert!(st.decoder_normal_ok);
                assert!(st.decoder_fn_lock_ok);
                assert!(st.dispatched_to_channel);
                saw_self_test = true;
            }
            if snap.last_sm_transition.contains("Listening") {
                saw_sm_transition = true;
            }
            if matches!(snap.phase, PipelinePhase::Listening | PipelinePhase::Done) {
                saw_listening_or_done = true;
            }
            if saw_self_test
                && saw_listening_or_done
                && saw_sm_transition
                && starts.load(Ordering::SeqCst) >= 1
            {
                break;
            }
        }
    }

    assert!(saw_self_test, "应收到合成 Fn 自测报告");
    assert!(saw_listening_or_done, "合成 Fn 注入后应驱动管线进入聆听/完成态");
    assert!(saw_sm_transition, "诊断快照应记录状态机迁移至 Listening 及原因");
    assert_eq!(
        starts.load(Ordering::SeqCst),
        1,
        "音频源应被真实启动恰好 1 次"
    );
    handle.shutdown();
}

#[test]
fn synthetic_fn_surfaces_explicit_error_when_mic_permission_denied() {
    let (_tmp, slot) = loaded_stub_slot();

    let factory: lexvox_core::AudioSourceFactory =
        Box::new(|| Box::new(FailingAudioSource::permission_denied("未勾选麦克风权限")));
    let hotkey = HotkeyController::simulated_only(TriggerKey::MacFn, "无权限自测");
    let (tx, rx) = mpsc::channel();
    let handle = PipelineRuntime::spawn_with_services(
        slot,
        factory,
        hotkey,
        TriggerConfig::default(),
        PipelineConfig::default(),
        RuntimeServices::default(),
        move |snap| {
            let _ = tx.send(snap);
        },
    )
    .expect("启动管线运行时");

    handle.run_synthetic_fn_self_test(true);

    let mut saw_error = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if let Ok(snap) = rx.recv_timeout(Duration::from_millis(50))
            && snap.phase == PipelinePhase::Error
        {
            let msg = snap.error_message.unwrap_or_default();
            assert!(msg.contains("麦克风权限"), "错误信息应明确指出麦克风权限：{msg}");
            saw_error = true;
            break;
        }
    }
    assert!(saw_error, "麦克风无权限时必须进入显式 Error 态而非静默失败");
    handle.shutdown();
}
