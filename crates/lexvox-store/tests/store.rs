use lexvox_store::{
    ActivationModeSetting, AppConfig, AudioCacheStore, AuditEdit, AuditHistoryStore, AuditRecord,
    BiasStrength, BlacklistStore, CURRENT_CONFIG_SCHEMA_VERSION, CacheConfig, ConfigStore,
    DiagnosticLogger, EditKind, FloatingDisplayMode, ImportMode, InjectionMode, LexiconScope,
    LogLevel, NumberNormMode, StoreDirs, TriggerKeySetting, UserLexiconEntry, UserLexiconStore,
    validate_writable_dir,
};
use std::{
    fs,
    time::{Duration, SystemTime},
};

#[test]
fn user_lexicon_crud_priority_toggle_and_persistence_across_restart() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let dirs = StoreDirs::new(tmp.path());
    dirs.ensure_all().expect("创建数据目录");

    // 1. 新增普通词条与英文专名别名词条
    let mut store = UserLexiconStore::open(dirs.user_lexicon_path()).expect("打开词表");
    let legal = store
        .upsert(
            UserLexiconEntry::new_term("表见代理")
                .with_weight(1.8)
                .with_scope(LexiconScope::Sector("民法".into())),
        )
        .expect("新增表见代理");
    let codex = store
        .upsert(UserLexiconEntry::new_english_alias("Codex", ["扣德克斯", "考德克斯"]).with_weight(2.2))
        .expect("新增 Codex 别名");
    let custom = store
        .upsert(UserLexiconEntry::new_term("法锤合规审查").with_weight(0.9))
        .expect("新增低权重词");

    // 2. 编辑、优先级调整、启停与删除
    let edited = store
        .update(
            &legal.id,
            UserLexiconEntry::new_term("表见代理")
                .with_aliases(["表件代理"])
                .with_weight(3.0)
                .with_scope(LexiconScope::Sector("民法".into())),
        )
        .expect("编辑词条");
    assert_eq!(edited.aliases, vec!["表件代理"]);

    store.set_enabled(&custom.id, false).expect("停用低权重词");
    store.set_weight(&codex.id, 2.5).expect("调整 Codex 权重");

    // 3. 模拟重启：重新从磁盘加载
    let mut reopened = UserLexiconStore::open(dirs.user_lexicon_path()).expect("重启加载词表");
    assert_eq!(reopened.entries().len(), 3);
    let enabled = reopened.enabled_entries();
    assert_eq!(enabled.len(), 2, "已停用词条不应出现在启用列表");
    assert_eq!(enabled[0].term, "表见代理", "权重 3.0 应排第一");
    assert_eq!(enabled[1].canonical_output(), "Codex", "权重 2.5 应排第二");
    assert_eq!(enabled[1].aliases, vec!["扣德克斯", "考德克斯"]);

    // 4. 删除并重启验证
    reopened.remove(&custom.id).expect("删除词条");
    let reopened2 = UserLexiconStore::open(dirs.user_lexicon_path()).expect("二次重启加载");
    assert_eq!(reopened2.entries().len(), 2);
    assert!(reopened2.get(&custom.id).is_none());
}

#[test]
fn user_lexicon_json_and_txt_import_export_roundtrip() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let dirs = StoreDirs::new(tmp.path());

    let mut src = UserLexiconStore::open(dirs.user_lexicon_path()).expect("打开源词表");
    src.upsert(
        UserLexiconEntry::new_term("善意取得")
            .with_aliases(["善意曲得"])
            .with_weight(2.0)
            .with_scope(LexiconScope::Sector("民法".into())),
    )
    .unwrap();
    src.upsert(
        UserLexiconEntry::new_english_alias("Codex", ["扣德克斯", "考德克斯"]).with_weight(1.6),
    )
    .unwrap();

    // JSON 无损往返
    let exported_json = src.export_json().expect("导出 JSON");
    let dst_json_path = tmp.path().join("lexicon/dst-json.jsonl");
    let mut dst_json = UserLexiconStore::open(&dst_json_path).unwrap();
    let rep_json = dst_json
        .import_json(&exported_json, ImportMode::Replace)
        .expect("导入 JSON");
    assert_eq!(rep_json.added, 2);
    assert_eq!(dst_json.entries(), src.entries());

    // TXT 导出与合并导入往返
    let exported_txt = src.export_txt();
    assert!(exported_txt.contains("善意取得\t善意曲得"));
    assert!(exported_txt.contains("Codex\t扣德克斯,考德克斯"));

    let dst_txt_path = tmp.path().join("lexicon/dst-txt.jsonl");
    let mut dst_txt = UserLexiconStore::open(&dst_txt_path).unwrap();
    dst_txt
        .upsert(UserLexiconEntry::new_term("现有词条"))
        .unwrap();
    let rep_txt = dst_txt
        .import_txt(&exported_txt, ImportMode::Merge)
        .expect("合并导入 TXT");
    assert_eq!(rep_txt.added, 2);
    assert_eq!(dst_txt.entries().len(), 3);
    let codex = dst_txt
        .entries()
        .iter()
        .find(|e| e.canonical_output() == "Codex")
        .expect("TXT 导入应识别英文专名别名");
    assert!(codex.is_english_alias());
    assert_eq!(codex.aliases, vec!["扣德克斯", "考德克斯"]);
}

#[test]
fn blacklist_config_and_audit_history_persist_across_restart() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let dirs = StoreDirs::new(tmp.path());

    // 黑名单持久化
    let mut bl = BlacklistStore::open(dirs.blacklist_path()).unwrap();
    bl.add("赠予", Some("赠与".into()), Some("用户保留原词".into()))
        .unwrap();
    bl.add("扣德克斯", None, Some("全局禁用替换".into()))
        .unwrap();

    let bl_reloaded = BlacklistStore::open(dirs.blacklist_path()).unwrap();
    assert!(bl_reloaded.is_blocked("赠予", "赠与"));
    assert!(!bl_reloaded.is_blocked("赠予", "其他词"));
    assert!(bl_reloaded.is_blocked("扣德克斯", "Codex"));
    assert!(bl_reloaded.is_blocked("扣德克斯", "任意词"));

    // 内部配置持久化（含剪贴板备选模式开关）
    let mut cfg_store = ConfigStore::load_or_default(dirs.config_path()).unwrap();
    assert_eq!(cfg_store.get(), &AppConfig::default());
    cfg_store.get_mut().injection.mode = InjectionMode::ClipboardPaste;
    cfg_store.get_mut().lexicon.bias_strength = BiasStrength::Strong;
    cfg_store.get_mut().lexicon.number_mode = NumberNormMode::PreserveLegal;
    cfg_store.save().unwrap();

    let cfg_reloaded = ConfigStore::load_or_default(dirs.config_path()).unwrap();
    assert_eq!(
        cfg_reloaded.get().injection.mode,
        InjectionMode::ClipboardPaste
    );
    assert_eq!(
        cfg_reloaded.get().lexicon.bias_strength,
        BiasStrength::Strong
    );

    // 审计四文本持久化 + 滚动上限
    let mut history = AuditHistoryStore::open(dirs.audit_history_path(), 2).unwrap();
    for i in 1..=3u64 {
        history
            .append(AuditRecord {
                id: 0,
                timestamp_ms: 1000 * i,
                lang: "zh-Hans".into(),
                raw_commit: format!("原文{i}"),
                after_correction: format!("纠错{i}"),
                after_polish: format!("润色{i}"),
                injected_text: format!("润色{i}"),
                edits: vec![AuditEdit {
                    kind: EditKind::StatutoryCanon,
                    source: "赠予".into(),
                    target: "赠与".into(),
                    confidence: 0.95,
                    reason: "法律语境规范".into(),
                }],
                injection_mode: "keystroke".into(),
                injection_succeeded: true,
                injection_error: None,
                lexicon_version: "chinese-legal-terms@37352d17".into(),
            })
            .unwrap();
    }
    let history_reloaded = AuditHistoryStore::open(dirs.audit_history_path(), 2).unwrap();
    assert_eq!(history_reloaded.records().len(), 2, "超过上限应滚动裁剪");
    assert_eq!(history_reloaded.records()[0].raw_commit, "原文2");
    assert_eq!(history_reloaded.records()[1].injected_text, "润色3");
}

#[test]
fn full_v4_config_defaults_roundtrip_and_v3_schema_migration() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let dirs = StoreDirs::new(tmp.path());

    // 1. 默认值符合 spec §10 / D7 / D8
    let mut store = ConfigStore::load_or_default(dirs.config_path()).unwrap();
    let def = store.get().clone();
    assert_eq!(def.schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
    assert!(!def.general.launch_at_login);
    assert_eq!(def.listen.activation_mode, ActivationModeSetting::HoldOrToggle);
    assert_eq!(def.listen.hold_threshold_ms, 300);
    assert_eq!(def.models.default_lang, "zh-Hans");
    assert_eq!(def.duration.soft_limit_secs, 120);
    assert!(def.duration.auto_continue);
    assert!(!def.duration.auto_stop_on_silence);
    assert!(!def.cache.enabled);
    assert_eq!(def.cache.retention_days, Some(3));
    assert_eq!(def.cache.max_size_mb, 200);
    assert_eq!(def.cache.max_entries, 100);
    assert!(!def.cache.clear_on_exit);
    assert!(def.history.enabled);
    assert_eq!(def.history.max_entries, 5000);
    assert!(def.engine.low_cpu);

    // 2. 全部九页字段修改并持久化往返
    {
        let cfg = store.get_mut();
        cfg.general.launch_at_login = true;
        cfg.listen.primary_key = TriggerKeySetting::MacOptionSpace;
        cfg.listen.activation_mode = ActivationModeSetting::PushToTalk;
        cfg.listen.hold_threshold_ms = 450;
        cfg.listen.mic_device = Some("USB Condenser Mic".into());
        cfg.listen.chime_enabled = true;
        cfg.listen.floating_display_mode = FloatingDisplayMode::WaveOnly;
        cfg.listen.keyboard_tested = true;
        cfg.models.default_lang = "zh-Hant".into();
        cfg.models.auto_paragraph = false;
        cfg.duration.soft_limit_secs = 240;
        cfg.duration.auto_continue = false;
        cfg.duration.auto_stop_on_silence = true;
        cfg.duration.auto_stop_silence_secs = 15;
        cfg.cache.enabled = true;
        cfg.cache.retention_days = Some(7);
        cfg.cache.max_size_mb = 50;
        cfg.cache.max_entries = 25;
        cfg.cache.clear_on_exit = true;
        cfg.history.max_entries = 1000;
        cfg.engine.low_cpu = false;
        cfg.engine.threads = 4;
        cfg.advanced.log_level = LogLevel::Debug;
        cfg.advanced.hook_enabled = true;
        cfg.advanced.hook_path = "/usr/bin/cat".into();
    }
    store.save().expect("保存完整配置");

    let reloaded = ConfigStore::load_or_default(dirs.config_path()).expect("重新读取完整配置");
    assert_eq!(reloaded.get(), store.get());

    // 3. V3 (schema_version=1) 仅含 injection/lexicon 的旧配置无缝迁移至 V4
    let v3_path = tmp.path().join("v3-config.json");
    fs::write(
        &v3_path,
        r#"{
            "schema_version": 1,
            "injection": { "mode": "clipboard_paste", "restore_clipboard": false },
            "lexicon": { "bias_strength": "strong", "filler_removal_enabled": true }
        }"#,
    )
    .unwrap();
    let migrated = ConfigStore::load_or_default(&v3_path).expect("应无损迁移 V3 配置");
    assert_eq!(migrated.get().schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
    assert_eq!(migrated.get().injection.mode, InjectionMode::ClipboardPaste);
    assert!(!migrated.get().injection.restore_clipboard);
    assert_eq!(migrated.get().lexicon.bias_strength, BiasStrength::Strong);
    assert!(migrated.get().lexicon.filler_removal_enabled);
    assert_eq!(migrated.get().duration.soft_limit_secs, 120);
    assert!(!migrated.get().cache.enabled);
}

#[test]
fn corrupted_config_falls_back_to_defaults_without_losing_lexicon_data() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let dirs = StoreDirs::new(tmp.path());
    dirs.ensure_all().unwrap();

    // 先写入真实自定义词表和黑名单
    let mut lex = UserLexiconStore::open(dirs.user_lexicon_path()).unwrap();
    lex.upsert(UserLexiconEntry::new_term("表见代理").with_weight(2.5))
        .unwrap();
    let mut bl = BlacklistStore::open(dirs.blacklist_path()).unwrap();
    bl.add("赠予", Some("赠与".into()), None).unwrap();

    // 人为破坏 config.json
    fs::write(dirs.config_path(), "{ corrupted json !!!").unwrap();

    // 恢复入口应回落默认值并返回明确提示，同时保留词表与黑名单完整无损
    let (recovered, warning) = ConfigStore::load_or_recover(dirs.config_path());
    assert!(warning.is_some(), "损坏恢复应返回用户可见提示");
    assert_eq!(recovered.get(), &AppConfig::default());

    let lex_after = UserLexiconStore::open(dirs.user_lexicon_path()).unwrap();
    assert_eq!(lex_after.entries().len(), 1);
    assert_eq!(lex_after.entries()[0].term, "表见代理");

    let bl_after = BlacklistStore::open(dirs.blacklist_path()).unwrap();
    assert!(bl_after.is_blocked("赠予", "赠与"));
}

#[test]
fn cache_cleanup_enforces_retention_days_size_count_and_clear_on_exit() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let cache_dir = tmp.path().join("audio-cache");
    validate_writable_dir(&cache_dir).expect("缓存目录应校验可写");
    let store = AudioCacheStore::new(&cache_dir);

    let now = SystemTime::now();

    // 辅助函数：写入指定字节大小与修改时间的 WAV 文件
    let write_sized_wav = |name: &str, bytes: usize, age_secs: u64| {
        let path = cache_dir.join(name);
        fs::write(&path, vec![0u8; bytes]).unwrap();
        let mtime = now - Duration::from_secs(age_secs);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
    };

    // 1. 按保留天数清理（10 天前文件超 3 天上限被删，1 天前文件保留）
    write_sized_wav("old-10d.wav", 4096, 10 * 86_400);
    write_sized_wav("fresh-1d.wav", 4096, 86_400);
    let age_cfg = CacheConfig {
        enabled: true,
        retention_days: Some(3),
        max_size_mb: 200,
        max_entries: 100,
        ..CacheConfig::default()
    };
    let age_rep = store.enforce_retention(&age_cfg, now).unwrap();
    assert_eq!(age_rep.removed_by_age, 1);
    assert_eq!(store.list_entries().len(), 1);
    assert_eq!(store.list_entries()[0].file_name, "fresh-1d.wav");

    // 2. 按条数上限清理（3 条限留 2 条，最旧先删）
    store.clear_all().unwrap();
    write_sized_wav("c1.wav", 2048, 300);
    write_sized_wav("c2.wav", 2048, 200);
    write_sized_wav("c3.wav", 2048, 100);
    let count_cfg = CacheConfig {
        enabled: true,
        retention_days: None,
        max_size_mb: 200,
        max_entries: 2,
        ..CacheConfig::default()
    };
    let count_rep = store.enforce_retention(&count_cfg, now).unwrap();
    assert_eq!(count_rep.removed_by_count, 1);
    let kept: Vec<String> = store
        .list_entries()
        .into_iter()
        .map(|e| e.file_name)
        .collect();
    assert_eq!(kept, vec!["c2.wav", "c3.wav"]);

    // 3. 按总大小上限清理（3 个 600KB 文件总计 1.8MB，上限 1MB -> 删最旧两个剩 600KB）
    store.clear_all().unwrap();
    write_sized_wav("s1.wav", 600_000, 300);
    write_sized_wav("s2.wav", 600_000, 200);
    write_sized_wav("s3.wav", 600_000, 100);
    let size_cfg = CacheConfig {
        enabled: true,
        retention_days: None,
        max_size_mb: 1,
        max_entries: 100,
        ..CacheConfig::default()
    };
    let size_rep = store.enforce_retention(&size_cfg, now).unwrap();
    assert_eq!(size_rep.removed_by_size, 2);
    assert_eq!(store.usage().file_count, 1);
    assert_eq!(store.list_entries()[0].file_name, "s3.wav");

    // 4. 退出时清理规则（clear_on_exit=true 时清空，false 时保留）
    let keep_exit_cfg = CacheConfig {
        clear_on_exit: false,
        ..CacheConfig::default()
    };
    assert_eq!(
        store.clear_on_exit_if_enabled(&keep_exit_cfg).unwrap().total_removed(),
        0
    );
    assert_eq!(store.usage().file_count, 1);

    let clear_exit_cfg = CacheConfig {
        clear_on_exit: true,
        ..CacheConfig::default()
    };
    let exit_rep = store.clear_on_exit_if_enabled(&clear_exit_cfg).unwrap();
    assert_eq!(exit_rep.removed_manual, 1);
    assert_eq!(store.usage().file_count, 0);
}

#[test]
fn lexicon_import_reports_line_level_errors_and_diag_export_redacts_paths() {
    let tmp = tempfile::tempdir().expect("创建临时目录");
    let mut lex = UserLexiconStore::open(tmp.path().join("lex.jsonl")).unwrap();

    // TXT 缺标准词报错指明第 2 行
    let bad_txt = "合法词条\n\t缺少标准词的别名\n";
    let err = lex.import_txt(bad_txt, ImportMode::Merge).unwrap_err();
    assert!(
        err.to_string().contains("第 2 行"),
        "TXT 导入错误应包含行号：{err}"
    );

    // JSON 语法错报错指明行与列
    let bad_json = "{\n  \"version\": 1,\n  broken\n}";
    let jerr = lex.import_json(bad_json, ImportMode::Merge).unwrap_err();
    assert!(
        jerr.to_string().contains("第 3 行"),
        "JSON 导入错误应包含行号：{jerr}"
    );

    // 诊断日志按级别过滤并脱敏路径用户名
    let log_path = tmp.path().join("logs/lexvox.log");
    let logger = DiagnosticLogger::new(&log_path, LogLevel::Warn);
    logger.log(LogLevel::Debug, "test", "不应被写入的调试日志");
    logger.log(LogLevel::Warn, "test", "路径 /Users/alice/LexVox 警告");
    let export_path = tmp.path().join("exported-diag.txt");
    let written = logger
        .export_redacted(&export_path, "App=0.1.0\n")
        .expect("导出诊断日志");
    assert_eq!(written, 1, "Debug 级别在 Warn 阈值下不应落盘");
    let exported = fs::read_to_string(&export_path).unwrap();
    assert!(exported.contains("App=0.1.0"));
    assert!(!exported.contains("不应被写入"));
}
