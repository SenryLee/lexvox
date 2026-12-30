use crate::{
    bias::{BiasSelection, select_bias_phrases},
    corpus::{IndexedTerm, LEXICON_VERSION, LegalLexicon},
    numbers::format_numbers,
    phonetic::{PhoneticMatch, compare_hanzi_phonetics, fuzzy_pinyin_key, is_all_cjk, is_cjk, plain_pinyin_keys},
};
use lexvox_store::{
    AuditEdit, BlacklistEntry, EditKind, LexiconConfig, LexiconScope, SpokenPolishStrength,
    UserLexiconEntry,
};
use std::collections::{HashMap, HashSet};

/// 纠错置信度门槛（spec §6.5 / §6.6：置信不足则不改）。
const CORRECTION_THRESHOLD: f32 = 0.75;

/// 常见 2 字日常词保护表（spec §6.5：≤2 字且为常见日常词默认不纠）。
const COMMON_DAILY_TWO_CHAR_WORDS: &[&str] = &[
    "方法", "办法", "问题", "时间", "地方", "朋友", "今天", "明天", "昨天", "工作", "学习",
    "生活", "意思", "关系", "情况", "影响", "结果", "开始", "结束", "方面", "主要", "一般",
    "正常", "合理", "安全", "简单", "重要", "明显", "实际", "正式", "特别", "专门", "共同",
    "相关", "有关", "其他", "另外", "可以", "已经", "因为", "所以", "但是", "虽然", "如果",
    "或者", "以及", "关于", "对于", "通过", "按照", "根据", "需要", "希望", "认为", "觉得",
    "知道", "明白", "理解", "发现", "感觉", "记得", "忘记", "喜欢", "帮助", "大家", "自己",
    "我们", "你们", "他们", "这个", "那个", "什么", "怎么", "一起", "一样", "一定", "一直",
    "非常", "比较", "其实", "原来", "后来", "现在", "以前", "以后", "应该", "必须", "应当",
    "一并", "附着", "土地", "建筑", "房屋", "公司", "企业", "学校", "医院", "银行", "电脑",
    "手机", "网络", "软件", "系统", "文件", "照片", "视频", "文章", "故事", "诗集", "礼物",
    "天气", "时候", "东西", "内容", "范围", "条件", "要求", "标准", "原则", "目标", "计划",
    "方案", "措施", "步骤", "流程", "细节", "重点", "方式", "手段", "工具", "技术", "产品",
    "服务", "市场", "价格", "成本", "收益", "风险", "机会", "项目", "说明", "解释", "分析",
    "研究", "讨论", "沟通", "联系", "合作", "管理", "控制", "检查", "同意", "反对", "支持",
    "处理", "决定", "选择", "准备", "完成", "增加", "减少", "改变", "保持", "存在", "发生",
    "出现", "属于", "包含", "作为", "称为", "个人", "单位", "部门", "组织", "机构", "人员",
    "发展", "建设", "基础", "设施", "十日", "五日", "三日", "七日", "十五", "三十",
    "补偿", "赔偿", "支付", "履行", "约定", "合同", "规定", "计算", "期限", "年限",
];

/// 中文功能词/边界助词，用于判定 2 字词与英文别名串是否处于合法整词边界。
const LEFT_BOUNDARY_CHARS: &[char] = &[
    '的', '了', '在', '是', '用', '叫', '把', '给', '让', '向', '对', '从', '与', '和', '或',
    '及', '并', '且', '但', '而', '若', '如', '按', '依', '据', '为', '于', '被', '将', '由',
    '经', '以', '不', '无', '未', '已', '应', '须', '可', '能', '这', '那', '该', '本', '此',
    '个', '款', '套', '版', '过', '开', '行', '名', '做', '入', '署', '置', '装', '者', '一',
];

const RIGHT_BOUNDARY_CHARS: &[char] = &[
    '的', '了', '吗', '呢', '吧', '啊', '和', '与', '跟', '或', '及', '在', '里', '中', '上',
    '下', '是', '有', '能', '可', '会', '要', '帮', '来', '去', '做', '写', '看', '查', '跑',
    '测', '编', '生', '改', '问', '说', '给', '把', '被', '对', '向', '到', '为', '之', '等',
    '版', '时', '后', '前', '内', '外', '不', '应', '须', '并', '且', '但', '而', '就', '也',
];

/// spec §6.6 英文专名别名引入上下文词（相邻出现时加权，孤立裸串置信不足不改）。
const ALIAS_LEFT_CONTEXT_CUES: &[&str] = &[
    "用", "使用", "通过", "是", "叫", "叫做", "名为", "这个", "那个", "这款", "那款", "打开",
    "运行", "调用", "接入", "部署", "配置", "安装", "启动", "在", "把", "给", "让", "的",
];

const ALIAS_RIGHT_CONTEXT_CUES: &[&str] = &[
    "帮", "来", "去", "做", "写", "看", "查", "跑", "测", "生成", "处理", "分析", "审查",
    "工具", "模型", "插件", "命令行", "终端", "助手", "代理", "代码", "版本", "的", "里", "中",
    "上", "吗", "吧",
];

/// 带停顿标点的明确口语填充词（仅位于句首或标点边界后清理，不伤正常词义）。
const BOUNDARY_FILLER_TOKENS: &[&str] = &[
    "嗯，", "嗯、", "嗯。", "呃，", "呃、", "呃。", "额，", "额、", "额。", "啊，", "啊、",
    "那个，", "那个、", "这个，", "这个、", "就是说，", "就是说、", "就是，", "就是、",
    "然后呢，", "然后呢、", "怎么说呢，", "怎么说呢、", "其实呢，", "其实呢、", "对吧，",
    "对吧、", "你知道吧，", "反正就是，",
];

/// 标准档额外清理的句中无标点口语拐杖短语（仅在明确非实义位置触发）。
const INLINE_FILLER_PHRASES: &[&str] = &[
    "怎么说呢", "你知道吧", "就是说", "然后呢", "其实呢", "对吧",
];

/// 仅对高度明确的代词/连词/虚词执行单字口吃去重（严禁碰合法叠词如「仅仅」「人人」「等等」「种种」「看看」「想想」「刚刚」）。
const STUTTER_SINGLE_CHARS: &[char] = &[
    '我', '你', '他', '她', '它', '这', '那', '就', '但', '因', '所', '如', '把', '被', '向',
    '按', '呃', '嗯', '啊',
];

/// 合法短语重复白名单防护（绝不可被短语去重规则误删的正常中文词组）。
const PROTECTED_REPEATED_PHRASES: &[&str] = &["人人", "年年", "天天", "条条", "款款", "仅仅"];

/// 句首或标点后紧跟实义句子的裸填充字（如「嗯我觉得」「呃根据民法典」「额本案」）。
const CLAUSE_STARTERS_AFTER_BARE_HESITATION: &[char] = &[
    '我', '你', '他', '她', '这', '那', '其', '因', '所', '如', '但', '按', '根', '依', '本',
    '原', '被', '双', '甲', '乙', '法', '合', '判', '裁', '仲', '申', '请', '关', '对', '在',
    '从', '经', '由', '应', '须', '可', '需', '要', '已', '未', '不', '没',
];

/// 单次定稿文本的后处理完整输出（支撑 spec §7.5 审计四文本的前三份）。
#[derive(Clone, Debug, PartialEq)]
pub struct PostProcessResult {
    /// 文本 1：原始定稿 commit 文本。
    pub raw_commit: String,
    /// 文本 2：法律同音/近音纠错 + 英文专名别名还原后的文本。
    pub after_correction: String,
    /// 文本 3：数字格式 + 可选口头语润色后的最终待上屏文本。
    pub after_polish: String,
    /// 逐条纠错与润色审计记录。
    pub edits: Vec<AuditEdit>,
    /// 句中命中的法律上下文锚点词（用于调试与上下文加权可解释性）。
    pub legal_anchors: Vec<String>,
    /// 句中命中的法律板块集合。
    pub sentence_sectors: Vec<String>,
}

/// 法律后处理引擎：封装内置 23,762 词库、用户自定义词表、黑名单与配置。
pub struct PostProcessor {
    lexicon: LegalLexicon,
    user_entries: Vec<UserLexiconEntry>,
    blacklist: Vec<BlacklistEntry>,
    config: LexiconConfig,
    daily_protected: HashSet<&'static str>,
}

impl PostProcessor {
    pub fn new(
        lexicon: LegalLexicon,
        user_entries: Vec<UserLexiconEntry>,
        blacklist: Vec<BlacklistEntry>,
        config: LexiconConfig,
    ) -> Self {
        let daily_protected: HashSet<&'static str> =
            COMMON_DAILY_TWO_CHAR_WORDS.iter().copied().collect();
        Self {
            lexicon,
            user_entries,
            blacklist,
            config,
            daily_protected,
        }
    }

    /// 快捷构造：加载内置 23,762 法律词库。
    pub fn with_builtin(
        user_entries: Vec<UserLexiconEntry>,
        blacklist: Vec<BlacklistEntry>,
        config: LexiconConfig,
    ) -> Self {
        Self::new(LegalLexicon::load_builtin(), user_entries, blacklist, config)
    }

    pub fn lexicon(&self) -> &LegalLexicon {
        &self.lexicon
    }

    pub fn config(&self) -> &LexiconConfig {
        &self.config
    }

    pub fn lexicon_version(&self) -> &'static str {
        LEXICON_VERSION
    }

    pub fn set_user_entries(&mut self, entries: Vec<UserLexiconEntry>) {
        self.user_entries = entries;
    }

    pub fn set_blacklist(&mut self, blacklist: Vec<BlacklistEntry>) {
        self.blacklist = blacklist;
    }

    pub fn set_config(&mut self, config: LexiconConfig) {
        self.config = config;
    }

    /// 为新开的 TinyASR 会话动态选取至多 32 个解码偏置短语（spec §6.4）。
    pub fn select_bias_phrases(&self) -> BiasSelection {
        select_bias_phrases(&self.lexicon, &self.user_entries, &self.config)
    }

    /// 按 spec §7.3 顺序执行定稿句后处理：
    /// 1. 英文专名别名纠错（§6.6）+ 法律同音/近音纠错（§6.5）；
    /// 2. 数字保文书原貌 / 法律条号数字还原（§5.3 / §7.3）；
    /// 3. 可选口头语删除（§7.3，默认关）。
    pub fn process(&self, raw_commit: &str) -> PostProcessResult {
        let mut edits = Vec::new();
        let (legal_anchors, sentence_sectors, _anchor_ranges) =
            self.detect_legal_context(raw_commit);

        // 第 2 步（spec §7.3）：英文专名别名纠错 + 法律同音/近音纠错
        let mut corrected = raw_commit.to_owned();
        if self.config.alias_correction_enabled {
            corrected = self.apply_english_aliases(&corrected, &mut edits);
        }
        if self.config.homophone_correction_enabled {
            corrected = self.apply_homophone_corrections(&corrected, &mut edits);
        }
        let after_correction = corrected.clone();

        // 第 3 步（spec §7.3）：数字处理（默认保文书原貌 + 法律条号数字还原）
        let mut polished = format_numbers(
            &after_correction,
            self.config.number_mode,
            !legal_anchors.is_empty(),
            &mut edits,
        );

        // 第 4 步（spec §7.3 + P6 增强）：保守型口语整理（关 / 轻度推荐 / 标准）
        let spoken_strength = self.config.effective_spoken_polish();
        if spoken_strength != SpokenPolishStrength::Off {
            polished = polish_spoken_chinese(&polished, spoken_strength, &mut edits);
        }

        PostProcessResult {
            raw_commit: raw_commit.to_owned(),
            after_correction,
            after_polish: polished,
            edits,
            legal_anchors,
            sentence_sectors,
        }
    }

    fn is_blacklisted(&self, source: &str, target: &str) -> bool {
        self.blacklist.iter().any(|b| {
            b.source_text == source
                && match &b.target_term {
                    None => true,
                    Some(t) => t == target,
                }
        })
    }

    /// 扫描句中已存在的合法法律锚点词，用于上下文加权与已有规范词保护（最长匹配非重叠）。
    fn detect_legal_context(&self, text: &str) -> (Vec<String>, Vec<String>, Vec<(usize, usize)>) {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut anchors = Vec::new();
        let mut anchor_seen: HashSet<String> = HashSet::new();
        let mut sectors = Vec::new();
        let mut sector_seen: HashSet<String> = HashSet::new();
        let mut ranges: Vec<(usize, usize)> = Vec::new();

        let user_cjk_terms: HashSet<&str> = self
            .user_entries
            .iter()
            .filter(|e| e.enabled && !e.is_english_alias())
            .map(|e| e.term.as_str())
            .collect();

        let mut i = 0usize;
        while i < chars.len() {
            if !is_cjk(chars[i].1) {
                i += 1;
                continue;
            }
            let max_len = (chars.len() - i).min(10);
            let mut matched = false;
            for len in (2..=max_len).rev() {
                if !(i..i + len).all(|k| is_cjk(chars[k].1)) {
                    continue;
                }
                let start_b = chars[i].0;
                let end_b = if i + len < chars.len() {
                    chars[i + len].0
                } else {
                    text.len()
                };
                let slice = &text[start_b..end_b];

                let in_user = user_cjk_terms.contains(slice);
                let builtin_secs = self.lexicon.sectors_of(slice);
                if in_user || builtin_secs.is_some() {
                    ranges.push((start_b, end_b));
                    // 常见 2 字日常词（即使也在综合词库里）不计为强法律语境锚点，防止日常句误触发法律语境
                    let is_strong_anchor =
                        len >= 3 || !self.daily_protected.contains(slice) || in_user;
                    if is_strong_anchor {
                        if anchor_seen.insert(slice.to_owned()) {
                            anchors.push(slice.to_owned());
                        }
                        if let Some(secs) = builtin_secs {
                            for s in secs {
                                if sector_seen.insert(s.to_owned()) {
                                    sectors.push(s.to_owned());
                                }
                            }
                        }
                    }
                    i += len;
                    matched = true;
                    break;
                }
            }
            if !matched {
                i += 1;
            }
        }
        (anchors, sectors, ranges)
    }

    /// spec §6.6 英文专名别名纠错层（四条防误伤规则：整词边界、上下文加权、黑名单、全量审计）。
    fn apply_english_aliases(&self, text: &str, edits: &mut Vec<AuditEdit>) -> String {
        // 收集所有启用的英文专名 (alias, canonical, weight)，按别名长度降序 + 权重降序排列
        let mut alias_rules: Vec<(&str, &str, f32)> = Vec::new();
        for entry in &self.user_entries {
            if !entry.enabled || !entry.is_english_alias() {
                continue;
            }
            let canonical = entry.canonical_output();
            for alias in &entry.aliases {
                if !alias.is_empty() {
                    alias_rules.push((alias.as_str(), canonical, entry.weight));
                }
            }
        }
        if alias_rules.is_empty() {
            return text.to_owned();
        }
        alias_rules.sort_by(|a, b| {
            b.0.chars()
                .count()
                .cmp(&a.0.chars().count())
                .then_with(|| b.2.total_cmp(&a.2))
        });

        let mut out = String::with_capacity(text.len());
        let mut pos = 0usize;

        while pos < text.len() {
            let mut replaced = false;
            for &(alias, canonical, weight) in &alias_rules {
                if !text[pos..].starts_with(alias) {
                    continue;
                }
                let end = pos + alias.len();
                let before = &text[..pos];
                let after = &text[end..];

                // 防误伤 1：整词边界
                if !has_valid_alias_boundary(before, after) {
                    continue;
                }

                // 防误伤 3：黑名单闭环
                if self.is_blacklisted(alias, canonical) {
                    continue;
                }

                // 防误伤 2：上下文加权（相邻有引入词加权通过；孤立裸串置信不足不改）
                let left_cue = ALIAS_LEFT_CONTEXT_CUES
                    .iter()
                    .find(|&&cue| before.trim_end().ends_with(cue))
                    .copied();
                let right_cue = ALIAS_RIGHT_CONTEXT_CUES
                    .iter()
                    .find(|&&cue| after.trim_start().starts_with(cue))
                    .copied();

                let mut confidence = 0.55_f32;
                if left_cue.is_some() {
                    confidence += 0.28;
                }
                if right_cue.is_some() {
                    confidence += 0.22;
                }
                if weight > 1.0 {
                    confidence += ((weight - 1.0) * 0.05).min(0.10);
                }
                // 孤立裸串（无任何左/右上下文引入词）即使权重较高也严守 spec §6.6 不改
                if left_cue.is_none() && right_cue.is_none() {
                    continue;
                }
                if confidence < CORRECTION_THRESHOLD {
                    continue;
                }

                // 防误伤 4：全量审计记录
                let cue_desc = match (left_cue, right_cue) {
                    (Some(l), Some(r)) => format!("左右引入上下文「{l}…{r}」"),
                    (Some(l), None) => format!("左引入上下文「{l}」"),
                    (None, Some(r)) => format!("右引入上下文「{r}」"),
                    (None, None) => unreachable!(),
                };
                edits.push(AuditEdit {
                    kind: EditKind::EnglishAlias,
                    source: alias.to_owned(),
                    target: canonical.to_owned(),
                    confidence: confidence.min(0.99),
                    reason: format!("英文专名别名整词还原（{cue_desc}，spec §6.6）"),
                });
                out.push_str(canonical);
                pos = end;
                replaced = true;
                break;
            }
            if !replaced {
                let ch = text[pos..].chars().next().unwrap();
                out.push(ch);
                pos += ch.len_utf8();
            }
        }
        out
    }

    /// spec §6.5 同音/近音法律词纠错（整词边界、用户词>当前板块>词长>上下文共现、短词保护、黑名单）。
    fn apply_homophone_corrections(&self, text: &str, edits: &mut Vec<AuditEdit>) -> String {
        let (anchors, sentence_sectors, protected_ranges) = self.detect_legal_context(text);
        let has_legal_context = !anchors.is_empty();
        let active_sectors: HashSet<&str> = self
            .config
            .enabled_sectors
            .iter()
            .map(String::as_str)
            .collect();
        let sentence_sector_set: HashSet<&str> =
            sentence_sectors.iter().map(String::as_str).collect();

        // 构建用户中文词条的显式别名表与拼音表（优先级始终高于内置词库，spec §6.2 / §6.5）
        let mut user_explicit_aliases: HashMap<&str, (&UserLexiconEntry, f32)> = HashMap::new();
        let mut user_by_plain: HashMap<String, Vec<&UserLexiconEntry>> = HashMap::new();
        let mut user_by_fuzzy: HashMap<String, Vec<&UserLexiconEntry>> = HashMap::new();

        for entry in &self.user_entries {
            if !entry.enabled || entry.is_english_alias() {
                continue;
            }
            for alias in &entry.aliases {
                user_explicit_aliases
                    .entry(alias.as_str())
                    .and_modify(|cur| {
                        if entry.weight > cur.1 {
                            *cur = (entry, entry.weight);
                        }
                    })
                    .or_insert((entry, entry.weight));
            }
            if is_all_cjk(&entry.term) {
                let char_len = entry.term.chars().count();
                for pk in plain_pinyin_keys(&entry.term) {
                    user_by_plain.entry(pk.clone()).or_default().push(entry);
                    if char_len >= 3 {
                        user_by_fuzzy
                            .entry(fuzzy_pinyin_key(&pk))
                            .or_default()
                            .push(entry);
                    }
                }
            }
        }

        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0usize;

        while i < chars.len() {
            let (start_b, ch) = chars[i];
            if !is_cjk(ch) {
                out.push(ch);
                i += 1;
                continue;
            }

            // 最长优先尝试 6..=2 字候选跨度；若当前位置起有更长合法规范词，仅在长度 <= 该规范词时才受保护，
            // 允许 3-6 字复合术语纠错（如「违约今」→「违约金」、「诉讼实效」→「诉讼时效」）超越 2 字前缀锚点。
            let max_span = (chars.len() - i).min(6);
            let mut chosen: Option<(usize, String, EditKind, f32, String)> = None;
            let mut matched_canonical_len: Option<usize> = None;

            for len in (2..=max_span).rev() {
                if !(i..i + len).all(|k| is_cjk(chars[k].1)) {
                    continue;
                }
                let end_b = if i + len < chars.len() {
                    chars[i + len].0
                } else {
                    text.len()
                };

                let span = &text[start_b..end_b];

                // spec §6.5：原词已是规范词库词本身（且非降级异形），整词保护，不再向下切更短子串
                if self.lexicon.is_canonical_term(span) {
                    matched_canonical_len = Some(len);
                    break;
                }

                // 不得撕裂跨越当前跨度的等长或更长受保护规范法律词
                if protected_ranges.iter().any(|&(ps, pe)| {
                    start_b < pe && end_b > ps && (pe - ps) >= (end_b - start_b)
                }) {
                    continue;
                }

                // 短词保护：≤2 字且为常见日常词默认不纠
                if len <= 2
                    && self.config.short_word_protection
                    && self.daily_protected.contains(span)
                {
                    continue;
                }

                let before = &text[..start_b];
                let after = &text[end_b..];

                // 整词边界校验：2 字词必须位于合法边界（防止任意跨词切出 2 字碎片）
                if len == 2 && !has_valid_cjk_word_boundary(before, after) {
                    continue;
                }

                // 收集并评分所有候选（用户词 > 法定规范清洗 > 当前板块 > 词长 > 上下文共现）
                let mut best: Option<(String, EditKind, f32, String)> = None;
                let mut consider = |target: String, kind: EditKind, score: f32, reason: String| {
                    if target == span || self.is_blacklisted(span, &target) {
                        return;
                    }
                    if score < CORRECTION_THRESHOLD {
                        return;
                    }
                    let replace_best = match &best {
                        None => true,
                        Some((_, _, cur_score, cur_target)) => {
                            score > *cur_score
                                || ((score - *cur_score).abs() < 1e-4
                                    && target.chars().count() > cur_target.chars().count())
                        }
                    };
                    if replace_best {
                        best = Some((target, kind, score, reason));
                    }
                };

                // 候选源 A：用户显式别名字典（最高优先级）
                if let Some(&(entry, weight)) = user_explicit_aliases.get(span) {
                    let score = (0.85 + (weight - 1.0).max(0.0) * 0.08).min(0.99);
                    consider(
                        entry.term.clone(),
                        EditKind::Homophone,
                        score,
                        format!("用户自定义词条别名优先匹配（权重 {:.1}）", entry.weight),
                    );
                }

                // 候选源 B：法定用语规范层（如「赠予」→「赠与」，必须具备法律语境共现才过线！）
                if let Some((canon, sec)) = self.lexicon.statutory_canonical_for(span) {
                    let pm = compare_hanzi_phonetics(span, canon);
                    let mut score: f32 = match pm {
                        PhoneticMatch::ExactToned => 0.50,
                        PhoneticMatch::ExactPlain => 0.42,
                        _ => 0.35,
                    };
                    score += 0.20; // 法定规范异形加成
                    if has_legal_context {
                        score += 0.20;
                        if sentence_sector_set.contains(sec) || active_sectors.contains(sec) {
                            score += 0.08;
                        }
                    } else if len <= 2 && self.config.short_word_protection {
                        // 无法律语境的日常短词（如「把诗集赠予老友」）置信不足不改！
                        score -= 0.12;
                    }
                    consider(
                        canon.to_owned(),
                        EditKind::StatutoryCanon,
                        score.min(0.98),
                        format!("法定规范用语同音纠错（板块：{sec}，句内法律锚点 {} 个）", anchors.len()),
                    );
                }

                // 候选源 C：用户自定义词条拼音同音/近音匹配（优先级高于内置 23,762 词库）
                let span_plain_keys = plain_pinyin_keys(span);
                for pk in &span_plain_keys {
                    if let Some(entries) = user_by_plain.get(pk) {
                        for entry in entries {
                            let pm = compare_hanzi_phonetics(span, &entry.term);
                            if pm < PhoneticMatch::ExactPlain {
                                continue;
                            }
                            let mut score = if pm == PhoneticMatch::ExactToned {
                                0.52
                            } else {
                                0.42
                            };
                            score += 0.32 * entry.weight.clamp(0.5, 2.0).min(1.5);
                            if len >= 3 {
                                score += 0.12;
                            }
                            if let LexiconScope::Sector(ref s) = entry.scope
                                && (active_sectors.contains(s.as_str())
                                    || sentence_sector_set.contains(s.as_str()))
                            {
                                score += 0.08;
                            }
                            consider(
                                entry.term.clone(),
                                EditKind::Homophone,
                                score.min(0.99),
                                format!("用户词条同音匹配（权重 {:.1}，优先级高于内置库）", entry.weight),
                            );
                        }
                    }
                    if len >= 3 {
                        let fk = fuzzy_pinyin_key(pk);
                        if let Some(entries) = user_by_fuzzy.get(&fk) {
                            for entry in entries {
                                let pm = compare_hanzi_phonetics(span, &entry.term);
                                if pm != PhoneticMatch::NearHomophone {
                                    continue;
                                }
                                let score = 0.34 + 0.32 * entry.weight.clamp(0.5, 2.0).min(1.5) + 0.12;
                                consider(
                                    entry.term.clone(),
                                    EditKind::NearHomophone,
                                    score.min(0.95),
                                    format!("用户词条近音匹配（权重 {:.1}）", entry.weight),
                                );
                            }
                        }
                    }
                }

                // 候选源 D：内置 23,762 法律词库拼音同音/近音匹配
                let splits_daily_word =
                    spans_splits_protected_word(before, span, after, &self.daily_protected);
                let has_numeral_unit = span_contains_numeral_unit(span);
                for pk in &span_plain_keys {
                    for cand in self.lexicon.lookup_plain_pinyin(pk) {
                        if let Some((score, kind, reason)) = score_builtin_candidate(
                            &self.lexicon,
                            span,
                            cand,
                            &active_sectors,
                            &sentence_sector_set,
                            has_legal_context,
                            self.config.short_word_protection,
                            false,
                            splits_daily_word,
                            has_numeral_unit,
                        ) {
                            consider(cand.term.clone(), kind, score, reason);
                        }
                    }
                    if len >= 3 {
                        let fk = fuzzy_pinyin_key(pk);
                        for cand in self.lexicon.lookup_fuzzy_pinyin(&fk) {
                            if let Some((score, kind, reason)) = score_builtin_candidate(
                                &self.lexicon,
                                span,
                                cand,
                                &active_sectors,
                                &sentence_sector_set,
                                has_legal_context,
                                self.config.short_word_protection,
                                true,
                                splits_daily_word,
                                has_numeral_unit,
                            ) {
                                consider(cand.term.clone(), kind, score, reason);
                            }
                        }
                    }
                }

                if let Some((target, kind, score, reason)) = best {
                    chosen = Some((len, target, kind, score, reason));
                    break;
                }
            }

            if let Some((len, target, kind, score, reason)) = chosen {
                let end_b = if i + len < chars.len() {
                    chars[i + len].0
                } else {
                    text.len()
                };
                edits.push(AuditEdit {
                    kind,
                    source: text[start_b..end_b].to_owned(),
                    target: target.clone(),
                    confidence: score,
                    reason,
                });
                out.push_str(&target);
                i += len;
            } else if let Some(canon_len) = matched_canonical_len {
                let end_b = if i + canon_len < chars.len() {
                    chars[i + canon_len].0
                } else {
                    text.len()
                };
                out.push_str(&text[start_b..end_b]);
                i += canon_len;
            } else {
                out.push(ch);
                i += 1;
            }
        }

        out
    }
}

#[allow(clippy::too_many_arguments)]
fn score_builtin_candidate(
    lexicon: &LegalLexicon,
    span: &str,
    cand: &IndexedTerm,
    active_sectors: &HashSet<&str>,
    sentence_sectors: &HashSet<&str>,
    has_legal_context: bool,
    short_word_protection: bool,
    fuzzy_only: bool,
    splits_daily_word: bool,
    has_numeral_unit: bool,
) -> Option<(f32, EditKind, String)> {
    let pm = compare_hanzi_phonetics(span, &cand.term);
    if fuzzy_only {
        if pm != PhoneticMatch::NearHomophone {
            return None;
        }
    } else if pm < PhoneticMatch::ExactPlain {
        return None;
    }

    let len = cand.char_len as usize;
    // 内置词库的普通 2 字词非法定清洗规则不做激进替换，严防日常同音短词误伤
    if len <= 2 && short_word_protection && !cand.is_statutory_canon {
        return None;
    }
    // 防止异调 3 字跨词撕裂常见日常词（如「建设发展」被「建设法」撕裂为「建设法展」）
    // 或覆盖中文数词+量词结构（如「起十日内」被「起始日」误改为「起始日内」）
    if len <= 3
        && pm < PhoneticMatch::ExactToned
        && !cand.is_statutory_canon
        && (splits_daily_word || has_numeral_unit)
    {
        return None;
    }
    // 近音匹配要求至少 3 字且有明确字符重合（至少 1 个字相同），防止无关系词误纠
    if pm == PhoneticMatch::NearHomophone {
        let shared_chars = span
            .chars()
            .zip(cand.term.chars())
            .filter(|(a, b)| a == b)
            .count();
        if len < 3 || shared_chars == 0 {
            return None;
        }
    }

    let mut score: f32 = match pm {
        PhoneticMatch::ExactToned => 0.48,
        PhoneticMatch::ExactPlain => 0.40,
        PhoneticMatch::NearHomophone => 0.30,
        PhoneticMatch::None => return None,
    };

    // 词长加成（spec §6.5：更长词优先）
    score += match len {
        2 => 0.0,
        3 => 0.16,
        4 => 0.24,
        _ => 0.30,
    };

    // 板块加成（当前选中板块 > 句中共现板块）
    let in_active_sector = cand
        .sector_ids
        .iter()
        .any(|&sid| active_sectors.contains(lexicon.sector_name(sid)));
    let in_sentence_sector = cand
        .sector_ids
        .iter()
        .any(|&sid| sentence_sectors.contains(lexicon.sector_name(sid)));

    if in_active_sector {
        score += 0.14;
    }
    if has_legal_context {
        score += 0.14;
        if in_sentence_sector {
            score += 0.08;
        }
    } else if len == 3 && pm == PhoneticMatch::ExactPlain && !cand.is_statutory_canon {
        // 无任何法律上下文锚点时，异调 3 字词降权，避免日常非法律句被综合词表误改
        score -= 0.12;
    }

    // 3 字及以上完全同音且共享至少 1 个汉字（如「违约今」→「违约金」、「诉讼实效」→「诉讼时效」）额外加置信
    let shared_chars = span
        .chars()
        .zip(cand.term.chars())
        .filter(|(a, b)| a == b)
        .count();
    if len >= 3 && shared_chars >= 1 && pm >= PhoneticMatch::ExactPlain {
        score += 0.12;
    }

    // 3 字完全不同字形但无任何法律语境时降分，防止巧合同音误伤
    if shared_chars == 0 && !has_legal_context {
        score -= 0.15;
    }

    let kind = if pm == PhoneticMatch::NearHomophone {
        EditKind::NearHomophone
    } else {
        EditKind::Homophone
    };
    let sector_names: Vec<&str> = cand
        .sector_ids
        .iter()
        .map(|&sid| lexicon.sector_name(sid))
        .collect();
    let reason = format!(
        "内置法律词库{}匹配（板块：{}，词长 {}）",
        if kind == EditKind::NearHomophone {
            "近音"
        } else {
            "同音"
        },
        sector_names.join("/"),
        len
    );
    Some((score.min(0.97), kind, reason))
}

/// 检查候选跨度的左右边界是否把一个高频 2 字日常词从中间撕开（例如 `建设发|展` 撕裂 `发展`）。
fn spans_splits_protected_word(
    before: &str,
    span: &str,
    after: &str,
    daily_protected: &HashSet<&'static str>,
) -> bool {
    if let (Some(last_c), Some(next_c)) = (span.chars().last(), after.chars().next()) {
        let mut pair = String::with_capacity(8);
        pair.push(last_c);
        pair.push(next_c);
        if daily_protected.contains(pair.as_str()) {
            return true;
        }
    }
    if let (Some(prev_c), Some(first_c)) = (before.chars().last(), span.chars().next()) {
        let mut pair = String::with_capacity(8);
        pair.push(prev_c);
        pair.push(first_c);
        if daily_protected.contains(pair.as_str()) {
            return true;
        }
    }
    false
}

/// 检查跨度内是否含「中文数词 + 时间/金额/法条量词」组合（如「十日」「五元」「三条」），避免被异调 3 字词误吞。
fn span_contains_numeral_unit(span: &str) -> bool {
    let chars: Vec<char> = span.chars().collect();
    chars.windows(2).any(|w| {
        matches!(
            w[0],
            '一' | '二' | '两' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千' | '万'
        ) && matches!(w[1], '日' | '天' | '月' | '年' | '元' | '条' | '款' | '项')
    })
}

fn has_valid_cjk_word_boundary(before: &str, after: &str) -> bool {
    let left_ok = match before.chars().last() {
        None => true,
        Some(c) if !is_cjk(c) => true,
        Some(c) => LEFT_BOUNDARY_CHARS.contains(&c),
    };
    let right_ok = match after.chars().next() {
        None => true,
        Some(c) if !is_cjk(c) => true,
        Some(c) => RIGHT_BOUNDARY_CHARS.contains(&c),
    };
    left_ok && right_ok
}

fn has_valid_alias_boundary(before: &str, after: &str) -> bool {
    let left_ok = match before.chars().last() {
        None => true,
        Some(c) if !is_cjk(c) => true,
        Some(c) => LEFT_BOUNDARY_CHARS.contains(&c),
    };
    let right_ok = match after.chars().next() {
        None => true,
        Some(c) if !is_cjk(c) => true,
        Some(c) => RIGHT_BOUNDARY_CHARS.contains(&c),
    };
    left_ok && right_ok
}

fn is_clause_boundary_char(c: char) -> bool {
    matches!(
        c,
        '，' | '。' | '；' | '！' | '？' | '：' | '、' | ',' | '.' | ';' | '!' | '?' | ':' | '\n' | ' '
    )
}

/// 保守型中文口语整理（P6）：
/// - `Light`（默认推荐）：清理句首/标点边界后的填充词、句首裸犹豫词（「嗯/呃/额」）、明确单字口吃与相邻 2–4 字重复短语；
///   严格保护「金额/数额/标的额」中的「额」、合法叠词（「仅仅/等等/种种/看看/刚刚」）以及全部法律术语和条号。
/// - `Standard`：在轻度基础上进一步清理句中无标点口语拐杖短语（如「就是说」「然后呢」「怎么说呢」「那个+代词/连词」）。
fn polish_spoken_chinese(
    text: &str,
    strength: SpokenPolishStrength,
    edits: &mut Vec<AuditEdit>,
) -> String {
    if text.is_empty() || strength == SpokenPolishStrength::Off {
        return text.to_owned();
    }

    let mut cur = text.to_owned();

    // 1. 清理句首或标点边界后的带停顿填充词（如「嗯，」「呃，」「那个，」「就是说，」「然后呢，」）
    cur = strip_boundary_fillers(&cur, edits);

    // 2. 清理句首或标点后紧接实义开头的裸犹豫字（如「嗯根据民法典」「呃我觉得」「额本案」）
    //    严守边界，绝不碰「金额」「数额」「标的额」「限额」等词内的「额」！
    cur = strip_boundary_bare_hesitation(&cur, edits);

    // 3. 标准档：清理句中无标点口语拐杖短语（「就是说」「然后呢」「怎么说呢」「对吧」及「那个+代词/连词」）
    if strength == SpokenPolishStrength::Standard {
        cur = strip_inline_standard_fillers(&cur, edits);
    }

    // 4. 轻度相邻重复短语合并（2..=4 字口语重复，如「这个这个」→「这个」「我觉得我觉得」→「我觉得」「根据根据」→「根据」）
    cur = dedup_adjacent_phrases(&cur, edits);

    // 5. 轻度单字口吃去重（仅限明确代词/连词/犹豫字，如「我我觉得」→「我觉得」「就就是」→「就是」「但但是」→「但是」）
    cur = dedup_stutter_single_chars(&cur, edits);

    // 6. 复跑一次边界填充清理（防止口吃合并后暴露出新边界填充如「嗯，嗯，」->「嗯，」残留）
    cur = strip_boundary_fillers(&cur, edits);

    // 7. 收口冗余标点（如删除句首填充后残留的孤立逗号/顿号，或双逗号「，，」）
    cleanup_orphan_punctuation(&cur)
}

fn strip_boundary_fillers(text: &str, edits: &mut Vec<AuditEdit>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0usize;
    let mut at_boundary = true;

    while pos < text.len() {
        if at_boundary {
            let mut matched = None;
            for &tok in BOUNDARY_FILLER_TOKENS {
                if text[pos..].starts_with(tok) {
                    matched = Some(tok);
                    break;
                }
            }
            if let Some(tok) = matched {
                // 避免把整句删空（例如用户真的只说了一个「嗯。」）
                let rest = &text[pos + tok.len()..];
                if !rest.trim().is_empty() || !out.trim().is_empty() {
                    edits.push(AuditEdit {
                        kind: EditKind::FillerRemoval,
                        source: tok.to_owned(),
                        target: String::new(),
                        confidence: 0.94,
                        reason: "口语整理：清理句首/停顿边界填充词（P6）".to_owned(),
                    });
                    pos += tok.len();
                    // 连续两个填充词（如「嗯，那个，」）继续保持边界态一起清理
                    continue;
                }
            }
        }
        let ch = text[pos..].chars().next().unwrap();
        out.push(ch);
        pos += ch.len_utf8();
        at_boundary = is_clause_boundary_char(ch);
    }
    out
}

fn strip_boundary_bare_hesitation(text: &str, edits: &mut Vec<AuditEdit>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut at_boundary = true;

    while i < chars.len() {
        let ch = chars[i];
        if at_boundary
            && matches!(ch, '嗯' | '呃' | '额')
            && i + 1 < chars.len()
            && CLAUSE_STARTERS_AFTER_BARE_HESITATION.contains(&chars[i + 1])
        {
            edits.push(AuditEdit {
                kind: EditKind::FillerRemoval,
                source: ch.to_string(),
                target: String::new(),
                confidence: 0.91,
                reason: "口语整理：清理句首/分句起点裸犹豫音节（P6）".to_owned(),
            });
            i += 1;
            continue;
        }
        out.push(ch);
        at_boundary = is_clause_boundary_char(ch);
        i += 1;
    }
    out
}

fn strip_inline_standard_fillers(text: &str, edits: &mut Vec<AuditEdit>) -> String {
    let mut cur = text.to_owned();
    for &phrase in INLINE_FILLER_PHRASES {
        if cur.contains(phrase) && cur.trim() != phrase {
            cur = cur.replace(phrase, "");
            edits.push(AuditEdit {
                kind: EditKind::FillerRemoval,
                source: phrase.to_owned(),
                target: String::new(),
                confidence: 0.88,
                reason: "口语整理（标准档）：清理句中口语拐杖短语（P6）".to_owned(),
            });
        }
    }

    // 清理句中无标点「呃/嗯」（严格不碰「额」以免误伤「数额/金额/标的额」）
    let chars: Vec<char> = cur.chars().collect();
    let mut out = String::with_capacity(cur.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if matches!(ch, '呃' | '嗯') && chars.len() > 2 {
            edits.push(AuditEdit {
                kind: EditKind::FillerRemoval,
                source: ch.to_string(),
                target: String::new(),
                confidence: 0.89,
                reason: "口语整理（标准档）：清理句中犹豫语气词（P6）".to_owned(),
            });
            i += 1;
            continue;
        }
        // 标准档：「那个」直接紧跟代词/指示词/连词（「那个我」「那个这」「那个就是」「那个按照」「那个根据」），
        // 绝不误删指向具体名词的「那个合同」「那个被告」「那个法院」！
        if ch == '那'
            && i + 2 < chars.len()
            && chars[i + 1] == '个'
            && matches!(
                chars[i + 2],
                '我' | '你' | '他' | '她' | '这' | '那' | '就' | '其' | '按' | '根' | '依' | '如' | '因' | '但'
            )
        {
            edits.push(AuditEdit {
                kind: EditKind::FillerRemoval,
                source: "那个".to_owned(),
                target: String::new(),
                confidence: 0.86,
                reason: "口语整理（标准档）：清理紧邻代词/连词前的口语填充「那个」（P6）".to_owned(),
            });
            i += 2;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn dedup_adjacent_phrases(text: &str, edits: &mut Vec<AuditEdit>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;

    while i < chars.len() {
        let mut collapsed = false;
        for len in (2..=4).rev() {
            if i + len * 2 <= chars.len()
                && chars[i..i + len].iter().all(|&c| is_cjk(c))
                && chars[i..i + len] == chars[i + len..i + len * 2]
            {
                let phrase: String = chars[i..i + len].iter().collect();
                if PROTECTED_REPEATED_PHRASES.contains(&phrase.as_str()) {
                    continue;
                }
                // 若 2 字短语两个字本身相同（如「常常常常」），跳过交给单字逻辑保守处理
                if len == 2 && chars[i] == chars[i + 1] {
                    continue;
                }
                let doubled = format!("{phrase}{phrase}");
                edits.push(AuditEdit {
                    kind: EditKind::FillerRemoval,
                    source: doubled,
                    target: phrase.clone(),
                    confidence: 0.93,
                    reason: "口语整理：合并相邻重复短语（P6）".to_owned(),
                });
                out.push_str(&phrase);
                i += len * 2;
                collapsed = true;
                break;
            }
        }
        if !collapsed {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn dedup_stutter_single_chars(text: &str, edits: &mut Vec<AuditEdit>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if STUTTER_SINGLE_CHARS.contains(&ch) {
            let mut end = i + 1;
            while end < chars.len() && chars[end] == ch {
                end += 1;
            }
            let run = end - i;
            if run >= 2 {
                // 仅在后续紧跟有效中文内容时归并口吃（如「我我觉得」「就就是」「但但是」），
                // 防止误改句尾语气或独立重复字
                let has_next_cjk = end < chars.len() && is_cjk(chars[end]);
                if has_next_cjk || matches!(ch, '呃' | '嗯' | '啊') {
                    let src: String = chars[i..end].iter().collect();
                    edits.push(AuditEdit {
                        kind: EditKind::FillerRemoval,
                        source: src,
                        target: ch.to_string(),
                        confidence: 0.90,
                        reason: "口语整理：合并单字口吃叠字（P6）".to_owned(),
                    });
                    out.push(ch);
                    i = end;
                    continue;
                }
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn cleanup_orphan_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    for ch in text.chars() {
        if out.is_empty() && matches!(ch, '，' | '、' | '；' | ',' | ';') {
            continue;
        }
        if matches!(ch, '，' | '、' | ',')
            && prev.is_some_and(|p| matches!(p, '，' | '。' | '；' | '！' | '？' | '：' | '、' | ','))
        {
            continue;
        }
        out.push(ch);
        prev = Some(ch);
    }
    out
}
