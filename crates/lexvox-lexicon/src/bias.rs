use crate::{corpus::LegalLexicon, phonetic::is_all_cjk};
use lexvox_store::{BiasStrength, LexiconConfig, UserLexiconEntry};
use std::collections::HashSet;

/// TinyASR `src/context.rs` 硬上限 `MAX_PHRASES = 32`（spec §0.2 / §6.3 / §6.4）。
///
/// 全量 23,762 法律词条绝不能一股脑塞进解码偏置，而须经本分层选取器挑出最关键的至多 32 短语，
/// 其余长尾全部由第③层上屏前同音/近音纠错兜底。
pub const MAX_TINYASR_BIAS_PHRASES: usize = 32;

/// 第①层解码偏置选取结果（附三层来源构成，便于诊断与报告透明呈现）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BiasSelection {
    pub phrases: Vec<String>,
    pub score: f32,
    pub user_count: usize,
    pub sector_count: usize,
    pub general_count: usize,
}

impl BiasSelection {
    pub fn as_str_refs(&self) -> Vec<&str> {
        self.phrases.iter().map(String::as_str).collect()
    }
}

/// 按 spec §6.4 分层选取至多 32 个解码偏置短语：
/// 1. 用户自定义启用词条（按权重降序，过滤掉纯 ASCII 英文专名——英文专名走 §6.6 上屏前别名层）；
/// 2. 当前选中常用板块词条（1–3 个板块轮询抽取，优先 2–6 字核心法律术语以适配 TinyASR 2–12 BPE token 过滤）；
/// 3. 综合板块核心高频法律词兜底补齐。
pub fn select_bias_phrases(
    lexicon: &LegalLexicon,
    user_entries: &[UserLexiconEntry],
    cfg: &LexiconConfig,
) -> BiasSelection {
    if cfg.bias_strength == BiasStrength::Off {
        return BiasSelection::default();
    }
    let score = cfg.effective_bias_score();
    if score <= 0.0 {
        return BiasSelection::default();
    }

    let mut out = BiasSelection {
        phrases: Vec::with_capacity(MAX_TINYASR_BIAS_PHRASES),
        score,
        ..BiasSelection::default()
    };
    let mut seen: HashSet<String> = HashSet::with_capacity(MAX_TINYASR_BIAS_PHRASES);

    // Tier 1: 用户自定义词（权重降序，跳过已停用与英文专名别名条目）
    let mut sorted_user: Vec<&UserLexiconEntry> = user_entries
        .iter()
        .filter(|e| e.enabled && !e.is_english_alias() && is_bias_eligible_phrase(&e.term))
        .collect();
    sorted_user.sort_by(|a, b| {
        b.weight
            .total_cmp(&a.weight)
            .then_with(|| b.term.chars().count().cmp(&a.term.chars().count()))
            .then_with(|| a.term.cmp(&b.term))
    });
    for entry in sorted_user {
        if out.phrases.len() >= MAX_TINYASR_BIAS_PHRASES {
            break;
        }
        if seen.insert(entry.term.clone()) {
            out.phrases.push(entry.term.clone());
            out.user_count += 1;
        }
    }

    // Tier 2: 当前选中板块词（多板块轮询均衡抽取，优先 2..=6 字清晰法律术语）
    if out.phrases.len() < MAX_TINYASR_BIAS_PHRASES {
        let sector_pools: Vec<Vec<&str>> = cfg
            .enabled_sectors
            .iter()
            .map(|sec| collect_ranked_sector_terms(&lexicon.terms_in_sector(sec)))
            .filter(|pool| !pool.is_empty())
            .collect();

        if !sector_pools.is_empty() {
            let mut cursors = vec![0usize; sector_pools.len()];
            loop {
                let mut progressed = false;
                for (idx, pool) in sector_pools.iter().enumerate() {
                    if out.phrases.len() >= MAX_TINYASR_BIAS_PHRASES {
                        break;
                    }
                    while cursors[idx] < pool.len() {
                        let cand = pool[cursors[idx]];
                        cursors[idx] += 1;
                        if seen.insert(cand.to_owned()) {
                            out.phrases.push(cand.to_owned());
                            out.sector_count += 1;
                            progressed = true;
                            break;
                        }
                    }
                }
                if !progressed || out.phrases.len() >= MAX_TINYASR_BIAS_PHRASES {
                    break;
                }
            }
        }
    }

    // Tier 3: 综合板块补齐剩余槽位
    if out.phrases.len() < MAX_TINYASR_BIAS_PHRASES {
        for cand in collect_ranked_sector_terms(&lexicon.terms_in_sector("综合")) {
            if out.phrases.len() >= MAX_TINYASR_BIAS_PHRASES {
                break;
            }
            if seen.insert(cand.to_owned()) {
                out.phrases.push(cand.to_owned());
                out.general_count += 1;
            }
        }
    }

    out
}

/// 判断词条是否适合送入 TinyASR `zh` 包 BPE 偏置（2–8 个汉字，避免过短/过长被 TinyASR 2–12 BPE token 过滤器丢弃）。
fn is_bias_eligible_phrase(term: &str) -> bool {
    let len = term.chars().count();
    (2..=8).contains(&len) && is_all_cjk(term)
}

/// 从指定板块筛选适合解码偏置的词条，优先 3–5 字高区分度法律术语，其次 2 字与 6 字术语。
fn collect_ranked_sector_terms<'a>(raw: &[&'a str]) -> Vec<&'a str> {
    let mut ranked: Vec<(u8, usize, &'a str)> = raw
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, t)| {
            let len = t.chars().count();
            (2..=6).contains(&len) && is_all_cjk(t)
        })
        .map(|(idx, t)| {
            let len = t.chars().count();
            // 优先 3–4 字术语（识别区分度最高），其次 2 字核心词与 5–6 字术语
            let tier = match len {
                3 | 4 => 0,
                2 => 1,
                5 => 2,
                _ => 3,
            };
            (tier, idx, t)
        })
        .collect();
    ranked.sort_by_key(|&(tier, idx, _)| (tier, idx));
    ranked.into_iter().map(|(_, _, s)| s).collect()
}
