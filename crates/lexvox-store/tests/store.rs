use lexvox_store::{
    AppConfig, AuditEdit, AuditHistoryStore, AuditRecord, BiasStrength, BlacklistStore,
    ConfigStore, EditKind, ImportMode, InjectionMode, LexiconScope, NumberNormMode, StoreDirs,
    UserLexiconEntry, UserLexiconStore,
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
