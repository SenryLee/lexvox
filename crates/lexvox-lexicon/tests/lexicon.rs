use lexvox_lexicon::{
    LEXICON_LICENSE, LEXICON_SOURCE_COMMIT, LegalLexicon, MAX_TINYASR_BIAS_PHRASES, PostProcessor,
};
use lexvox_store::{
    BiasStrength, BlacklistEntry, EditKind, LexiconConfig, LexiconScope, NumberNormMode,
    UserLexiconEntry,
};
use std::time::Instant;

#[test]
fn builtin_legal_lexicon_loads_23762_terms_across_17_sectors_within_budget() {
    let t0 = Instant::now();
    let lex = LegalLexicon::load_builtin();
    let elapsed = t0.elapsed();
    let stats = lex.stats();

    assert_eq!(stats.raw_term_count, 23_762);
    assert_eq!(stats.sector_count, 17);
    assert_eq!(stats.license, LEXICON_LICENSE);
    assert_eq!(stats.source_commit, LEXICON_SOURCE_COMMIT);
    assert!(
        lex.is_canonical_term("赠与"),
        "运行时法定规范层应确保「赠与」进入规范词表"
    );
    assert!(
        !lex.is_canonical_term("赠予"),
        "非规范异形「赠予」不应屏蔽法定词「赠与」纠错"
    );
    assert!(
        elapsed.as_secs_f64() < 2.0,
        "23,762 词拼音索引构建应在秒级内完成，实际 {elapsed:?}"
    );
}

#[test]
fn v2_legal_sample_corrects_zengyu_and_restores_article_number_via_real_processor() {
    let processor = PostProcessor::with_builtin(vec![], vec![], LexiconConfig::default());
    let raw = "根据《中华人民共和国民法典》第356条的规定，建设用地使用权转让、互换、出资或者赠予的，附着于该土地上的建筑物应当一并处分。";

    let t0 = Instant::now();
    let res = processor.process(raw);
    let elapsed = t0.elapsed();

    assert_eq!(res.raw_commit, raw);
    assert_eq!(
        res.after_correction,
        "根据《中华人民共和国民法典》第356条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。",
        "纠错层应把法律语境中的「赠予」纠为「赠与」，且不得误伤其他词"
    );
    assert_eq!(
        res.after_polish,
        "根据《中华人民共和国民法典》第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。",
        "润色层应在法律条号语境把「第356条」还原为「第三百五十六条」"
    );
    assert!(
        res.edits
            .iter()
            .any(|e| e.kind == EditKind::StatutoryCanon && e.source == "赠予" && e.target == "赠与"),
        "审计记录应包含「赠予→赠与」，实际：{:?}",
        res.edits
    );
    assert!(
        res.edits
            .iter()
            .any(|e| e.kind == EditKind::NumberFormat && e.source == "第356条" && e.target == "第三百五十六条"),
        "审计记录应包含「第356条→第三百五十六条」，实际：{:?}",
        res.edits
    );
    assert!(
        elapsed.as_millis() < 30,
        "单句纠错润色须满足 spec §13 ≤30ms 预算，实际 {elapsed:?}"
    );
}

#[test]
fn general_homophone_and_near_homophone_legal_terms_correct_without_hardcoding() {
    let processor = PostProcessor::with_builtin(vec![], vec![], LexiconConfig::default());

    let r1 = processor.process("根据民法典规定，被告应当向原告支付违约今，否则超过诉讼实效。");
    assert!(
        r1.after_polish.contains("违约金"),
        "同音误识「违约今」应纠为「违约金」，实际：{}",
        r1.after_polish
    );
    assert!(
        r1.after_polish.contains("诉讼时效"),
        "同音误识「诉讼实效」应纠为「诉讼时效」，实际：{}",
        r1.after_polish
    );
}

#[test]
fn legitimate_homophones_and_daily_sentences_are_not_falsely_modified() {
    let processor = PostProcessor::with_builtin(vec![], vec![], LexiconConfig::default());

    // 1. 日常非法律语境中的「赠予」：短词保护 + 无法律锚点共现 -> 不改
    let s1 = "老朋友把这本珍藏的诗集赠予了我。";
    let r1 = processor.process(s1);
    assert_eq!(r1.after_polish, s1, "日常非法律语境不应强改「赠予」");
    assert!(r1.edits.is_empty());

    // 2. 合法同音法律词对「权利」与「权力」：二者均为规范词库词 -> 互不误改
    let s2 = "公民依法享有民事权利，任何单位不得滥用行政权力。";
    let r2 = processor.process(s2);
    assert_eq!(r2.after_polish, s2, "合法同音词「权利/权力」不得互相误改");
    assert!(r2.edits.is_empty());

    // 3. 日常 2 字高频同音词句 -> 不误改
    let s3 = "我们需要寻找解决这个问题的有效方法。";
    let r3 = processor.process(s3);
    assert_eq!(r3.after_polish, s3, "日常高频词「方法/问题」不得被误改");
    assert!(r3.edits.is_empty());
}

#[test]
fn number_boundaries_preserve_dates_case_numbers_amounts_and_non_legal_tiao() {
    let processor = PostProcessor::with_builtin(vec![], vec![], LexiconConfig::default());

    let legal_mix = "2026年12月30日，案号(2026)京01民初123号判决依据刑法第12条第2款及第123条之1，判令支付人民币50000元及违约金五万元整，利率15%。";
    let res = processor.process(legal_mix);
    assert!(res.after_polish.contains("2026年12月30日"), "日期不改");
    assert!(res.after_polish.contains("(2026)京01民初123号"), "案号不改");
    assert!(res.after_polish.contains("第十二条第二款"), "条与款均还原");
    assert!(res.after_polish.contains("第一百二十三条之一"), "之一条号还原");
    assert!(res.after_polish.contains("人民币50000元"), "阿拉伯金额拿不准不改");
    assert!(res.after_polish.contains("五万元整"), "中文金额保原貌");
    assert!(res.after_polish.contains("15%"), "百分比不改");

    let daily_tiao = "往前走第3条路左转，再看下第2条评论。";
    let res_daily = processor.process(daily_tiao);
    assert_eq!(res_daily.after_polish, daily_tiao, "非法律条号「第3条路/第2条评论」不得误改");

    // 关闭数字处理时完全直通
    let off_cfg = LexiconConfig {
        number_mode: NumberNormMode::Off,
        ..Default::default()
    };
    let off_proc = PostProcessor::with_builtin(vec![], vec![], off_cfg);
    assert_eq!(
        off_proc.process("民法典第356条").after_polish,
        "民法典第356条"
    );
}

#[test]
fn english_proper_noun_alias_respects_all_four_anti_false_positive_rules() {
    let codex = UserLexiconEntry::new_english_alias("Codex", ["扣德克斯", "考德克斯"]);
    let processor = PostProcessor::with_builtin(vec![codex.clone()], vec![], LexiconConfig::default());

    // 正例：已登记专名 + 整词边界 + 引入上下文「用…帮」-> 还原原大小写 Codex + 审计记录
    let r_hit = processor.process("用扣德克斯帮我看一下这个案子。");
    assert_eq!(r_hit.after_polish, "用Codex帮我看一下这个案子。");
    assert!(
        r_hit
            .edits
            .iter()
            .any(|e| e.kind == EditKind::EnglishAlias && e.source == "扣德克斯" && e.target == "Codex"),
        "别名替换必须写入审计记录"
    );

    // 反例 1（孤立裸串）：无上下文引入词 -> 置信不足不改（spec §6.6 第 2 条）
    let r_bare = processor.process("扣德克斯。");
    assert_eq!(r_bare.after_polish, "扣德克斯。", "孤立裸串置信不足不得还原");

    // 反例 2（整词边界）：嵌在无关中文词中间 -> 不改（spec §6.6 第 1 条）
    let r_mid = processor.process("阿扣德克斯山脉风景很好。");
    assert_eq!(
        r_mid.after_polish, "阿扣德克斯山脉风景很好。",
        "长词中间同形子串不得误替换"
    );

    // 反例 3（未登记专名）：维持 D1 不支持口径
    let r_unreg = processor.process("用克劳德帮我看一下这个案子。");
    assert_eq!(
        r_unreg.after_polish, "用克劳德帮我看一下这个案子。",
        "未登记英文专名不得凭空还原"
    );

    // 反例 4（黑名单闭环）：加入黑名单后即使有上下文也永不替换（spec §6.6 第 3 条）
    let bl = vec![BlacklistEntry {
        source_text: "扣德克斯".into(),
        target_term: Some("Codex".into()),
        reason: Some("测试拉黑".into()),
        created_at_ms: 1,
    }];
    let proc_bl = PostProcessor::with_builtin(vec![codex], bl, LexiconConfig::default());
    let r_bl = proc_bl.process("用扣德克斯帮我看一下这个案子。");
    assert_eq!(
        r_bl.after_polish, "用扣德克斯帮我看一下这个案子。",
        "黑名单命中后永不替换"
    );
}

#[test]
fn user_terms_outrank_builtin_blacklist_blocks_homophone_and_bias_caps_at_32() {
    // 1. 用户自定义词条优先级高于内置词库
    let user_term = UserLexiconEntry::new_term("法锤合规")
        .with_weight(2.5)
        .with_scope(LexiconScope::Sector("民法".into()));
    let codex = UserLexiconEntry::new_english_alias("Codex", ["扣德克斯"]).with_weight(3.0);
    let disabled = UserLexiconEntry::new_term("已停用词条").with_enabled(false);

    let processor = PostProcessor::with_builtin(
        vec![user_term, codex, disabled],
        vec![BlacklistEntry {
            source_text: "赠予".into(),
            target_term: Some("赠与".into()),
            reason: Some("用户手动拉黑".into()),
            created_at_ms: 1,
        }],
        LexiconConfig::default(),
    );

    let r_user = processor.process("本次合同需要发锤合规审核。");
    assert_eq!(r_user.after_polish, "本次合同需要法锤合规审核。");

    // 黑名单阻断法定纠错「赠予→赠与」
    let r_bl = processor.process("民法典规定转让或者赠予的应当处分。");
    assert!(
        r_bl.after_polish.contains("赠予"),
        "黑名单生效后不应再纠「赠予」"
    );

    // 2. 第①层解码偏置严格 ≤32 短语：用户启用中文词优先、跳过停用词与英文专名别名、其余由选中板块补齐
    let sel = processor.select_bias_phrases();
    assert_eq!(sel.phrases.len(), MAX_TINYASR_BIAS_PHRASES);
    assert_eq!(sel.phrases[0], "法锤合规", "用户启用词条应排在 32 短语首位");
    assert!(
        !sel.phrases.iter().any(|p| p == "Codex"),
        "英文专名不进中文解码偏置（spec §6.6）"
    );
    assert!(
        !sel.phrases.iter().any(|p| p == "已停用词条"),
        "停用词条不得进偏置"
    );
    assert!(sel.user_count == 1 && sel.sector_count > 0);
    assert!((sel.score - 1.3).abs() < 1e-5);

    // 偏置关闭档返回空列表
    let off_cfg = LexiconConfig {
        bias_strength: BiasStrength::Off,
        ..Default::default()
    };
    let off_proc = PostProcessor::with_builtin(vec![], vec![], off_cfg);
    let off_sel = off_proc.select_bias_phrases();
    assert!(off_sel.phrases.is_empty());
    assert_eq!(off_sel.score, 0.0);
}

#[test]
fn v014_statutory_norms_and_false_edit_guards() {
    let proc = PostProcessor::with_builtin(vec![], vec![], LexiconConfig::default());

    // 1. 误改回归防护：日常句「基础设施建设发展」与法条期日「起十日内」绝不得被异调 3 字词破坏
    let daily = "该地区近年来基础设施建设发展迅速。";
    assert_eq!(
        proc.process(daily).after_polish,
        daily,
        "非法律日常句中的「建设发展」不得被误改为「建设法展」"
    );

    let deadline = "被告应当于本判决生效之日起十日内向原告支付违约金。";
    let deadline_out = proc.process(deadline).after_polish;
    assert!(
        deadline_out.contains("起十日内"),
        "「起十日内」不得被异调词「起始日」误改，实际输出：{deadline_out}"
    );

    // 2. 《立法技术规范》法定规范用语纠偏（仅在法律语境下触发）
    let ruling = "当事人申请财产保全的，人民法院应当在接受申请后四十八小时内做出裁定。";
    let ruling_out = proc.process(ruling).after_polish;
    assert!(
        ruling_out.contains("作出裁定"),
        "法律语境下「做出裁定」应规范为「作出裁定」，实际输出：{ruling_out}"
    );

    let retrial = "当事人对已经发生法律效应的判决，可以向上一级人民法院申请在审。";
    let retrial_out = proc.process(retrial).after_polish;
    assert!(
        retrial_out.contains("法律效力") && retrial_out.contains("申请再审"),
        "法律语境下「法律效应/申请在审」应纠正为「法律效力/申请再审」，实际输出：{retrial_out}"
    );
}

#[test]
fn p6_spoken_polish_cleans_fillers_and_stutters_without_harming_legal_terms() {
    let light = PostProcessor::with_builtin(
        vec![],
        vec![],
        LexiconConfig {
            spoken_polish_strength: lexvox_store::SpokenPolishStrength::Light,
            ..LexiconConfig::default()
        },
    );
    let standard = PostProcessor::with_builtin(
        vec![],
        vec![],
        LexiconConfig {
            spoken_polish_strength: lexvox_store::SpokenPolishStrength::Standard,
            ..LexiconConfig::default()
        },
    );

    // 1. 轻度档：句首填充、单字口吃、重复短语均被清理，条号还原同步生效
    assert_eq!(
        light
            .process("嗯，我我觉得这个这个应当按民法典第356条处理。")
            .after_polish,
        "我觉得这个应当按民法典第三百五十六条处理。"
    );

    // 2. 标准档：进一步清理无标点口语拐杖，同时严保「标的额」「金额」「数额」与「那个合同」
    assert_eq!(
        standard
            .process("那个我觉得就是说本案的标的额较大，应该核对金额和份额。")
            .after_polish,
        "我觉得本案的标的额较大，应该核对金额和份额。"
    );
    let keep_legal = "那个合同的定金数额不得超过标的额的百分之二十，这仅仅是初步审查等等。";
    assert_eq!(light.process(keep_legal).after_polish, keep_legal);
    assert_eq!(standard.process(keep_legal).after_polish, keep_legal);
}
