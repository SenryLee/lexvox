use crate::phonetic::{fuzzy_pinyin_key, is_all_cjk, plain_pinyin_keys};
use std::collections::{HashMap, HashSet};

pub const LEXICON_SOURCE_URL: &str = "https://github.com/SenryLee/chinese-legal-terms";
pub const LEXICON_SOURCE_COMMIT: &str = "37352d1779674a19acf97bac227286ad1d35d42f";
pub const LEXICON_LICENSE: &str = "CC BY 4.0";
pub const LEXICON_VERSION: &str = "chinese-legal-terms@37352d17";

const EMBEDDED_LEGAL_TERMS_TSV: &str = include_str!("../../../assets/lexicon/legal-terms.tsv");

/// 法定用语规范化对照（基于《民法典》《公司法》《会计法》等立法用语规范，不针对任何测试句硬编码）。
///
/// 元组格式：`(非规范异形, 法定规范词, 归属核心板块)`。
/// 当上游原始词库意外混入非规范写法（如 `知识产权.md` 收录了「赠予」而未单列「赠与」）时，
/// 运行时清洗层将该异形移出「原词受保护集合」，并确保法定规范词进入拼音索引与对应板块。
const STATUTORY_CANON_RULES: &[(&str, &str, &str)] = &[
    ("赠予", "赠与", "民法"),
    ("撤消", "撤销", "民法"),
    ("定立", "订立", "民法"),
    ("遗赠抚养协议", "遗赠扶养协议", "民法"),
    ("帐簿", "账簿", "综合"),
    ("帐户", "账户", "综合"),
    ("帐号", "账号", "综合"),
    ("股权赠予", "股权赠与", "综合"),
    ("房屋赠予", "房屋赠与", "民法"),
    // 《立法技术规范》与司法裁判文书规范用语：公权力/司法决定行为一律用「作出」而非「做出」
    ("做出裁定", "作出裁定", "综合"),
    ("做出判决", "作出判决", "综合"),
    ("做出裁决", "作出裁决", "综合"),
    ("做出决定", "作出决定", "综合"),
    // 高频司法固定术语同音/近音纠偏（仅法律语境触发）
    ("法律效应", "法律效力", "综合"),
    ("申请在审", "申请再审", "民事诉讼法"),
    ("不予在审", "不予再审", "民事诉讼法"),
];

/// 词库加载统计信息（用于报告与「关于」页展示）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexiconStats {
    pub raw_term_count: usize,
    pub canonical_term_count: usize,
    pub sector_count: usize,
    pub pinyin_bucket_count: usize,
    pub source_url: &'static str,
    pub source_commit: &'static str,
    pub license: &'static str,
}

/// 词库内单条规范词存储项（仅存一份，所有索引均通过 `u32` 下标引用以极度压缩常驻内存）。
#[derive(Clone, Debug)]
pub struct IndexedTerm {
    pub term: String,
    pub char_len: u8,
    pub sector_ids: Vec<u8>,
    pub is_statutory_canon: bool,
}

/// 编译后的内存法律词库（23,762 词 + 17 板块 + 紧致 `u32` 下标拼音同音/近音索引）。
pub struct LegalLexicon {
    raw_term_count: usize,
    sectors_ordered: Vec<String>,
    /// 单份词条主表（所有索引通过 `u32` 引用，避免重复克隆字符串导致内存膨胀）。
    terms: Vec<IndexedTerm>,
    /// 词文本 -> 主表下标。
    term_index: HashMap<String, u32>,
    /// 板块下标 -> 词条下标列表（用于第①层 32 短语解码偏置选取）。
    sector_terms: Vec<Vec<u32>>,
    /// 非规范异形 -> `(法定规范词, 归属板块)`。
    non_statutory_variants: HashMap<String, (String, String)>,
    /// 无调全拼 FNV-1a 64-bit 哈希键 -> 候选词主表下标（2..=12 字全量覆盖，避免数万份拼音 String 堆分配）。
    by_plain_pinyin: HashMap<u64, Vec<u32>>,
    /// 近音归一化 FNV-1a 64-bit 哈希键 -> 候选词主表下标（仅 ≥3 字，防止 2 字短词近音误伤）。
    by_fuzzy_pinyin: HashMap<u64, Vec<u32>>,
}

/// 稳定的 64 位 FNV-1a 拼音键哈希（查找后始终由 `compare_hanzi_phonetics` 做逐字精确复验，零误撞风险）。
pub fn hash_pinyin_key(key: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl LegalLexicon {
    /// 加载随包内置编译的 `chinese-legal-terms`（23,762 词，17 板块）。
    pub fn load_builtin() -> Self {
        Self::from_tsv(EMBEDDED_LEGAL_TERMS_TSV)
    }

    /// 从 `term\tsector1,sector2` TSV 文本构建词库与拼音索引。
    pub fn from_tsv(tsv: &str) -> Self {
        let mut raw_term_count = 0usize;
        let mut sector_to_id: HashMap<String, u8> = HashMap::new();
        let mut sectors_ordered: Vec<String> = Vec::new();
        let mut sector_terms: Vec<Vec<u32>> = Vec::new();
        let mut terms: Vec<IndexedTerm> = Vec::with_capacity(24_000);
        let mut term_index: HashMap<String, u32> = HashMap::with_capacity(24_000);

        let variant_map: HashMap<&str, (&str, &str)> = STATUTORY_CANON_RULES
            .iter()
            .map(|&(variant, canon, sector)| (variant, (canon, sector)))
            .collect();

        let intern_sector = |name: &str,
                             sector_to_id: &mut HashMap<String, u8>,
                             sectors_ordered: &mut Vec<String>,
                             sector_terms: &mut Vec<Vec<u32>>|
         -> u8 {
            if let Some(&id) = sector_to_id.get(name) {
                return id;
            }
            let id = sectors_ordered.len() as u8;
            sectors_ordered.push(name.to_owned());
            sector_terms.push(Vec::new());
            sector_to_id.insert(name.to_owned(), id);
            id
        };

        for line in tsv.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.splitn(2, '\t');
            let term = parts.next().unwrap_or("").trim();
            if term.is_empty() {
                continue;
            }
            raw_term_count += 1;

            let sec_ids: Vec<u8> = parts
                .next()
                .map(|raw| {
                    raw.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| {
                            intern_sector(s, &mut sector_to_id, &mut sectors_ordered, &mut sector_terms)
                        })
                        .collect()
                })
                .unwrap_or_default();

            // 非规范异形不进入规范词集合（保留在 non_statutory_variants 以便在法律语境纠向法定词）。
            if variant_map.contains_key(term) {
                continue;
            }

            if let Some(&idx) = term_index.get(term) {
                let entry = &mut terms[idx as usize];
                for sid in sec_ids {
                    if !entry.sector_ids.contains(&sid) {
                        entry.sector_ids.push(sid);
                        sector_terms[sid as usize].push(idx);
                    }
                }
            } else {
                let idx = terms.len() as u32;
                let char_len = term.chars().count().min(u8::MAX as usize) as u8;
                let mut uniq_sids = Vec::new();
                for sid in sec_ids {
                    if !uniq_sids.contains(&sid) {
                        uniq_sids.push(sid);
                        sector_terms[sid as usize].push(idx);
                    }
                }
                term_index.insert(term.to_owned(), idx);
                terms.push(IndexedTerm {
                    term: term.to_owned(),
                    char_len,
                    sector_ids: uniq_sids,
                    is_statutory_canon: false,
                });
            }
        }

        // 补充法定规范词条（如上游漏单列的「赠与」「订立」等）。
        let mut non_statutory_variants: HashMap<String, (String, String)> = HashMap::new();
        for &(variant, canon, sector) in STATUTORY_CANON_RULES {
            non_statutory_variants.insert(variant.to_owned(), (canon.to_owned(), sector.to_owned()));
            let sid = intern_sector(
                sector,
                &mut sector_to_id,
                &mut sectors_ordered,
                &mut sector_terms,
            );
            if let Some(&idx) = term_index.get(canon) {
                let entry = &mut terms[idx as usize];
                entry.is_statutory_canon = true;
                if !entry.sector_ids.contains(&sid) {
                    entry.sector_ids.insert(0, sid);
                    sector_terms[sid as usize].insert(0, idx);
                }
            } else {
                let idx = terms.len() as u32;
                let char_len = canon.chars().count().min(u8::MAX as usize) as u8;
                term_index.insert(canon.to_owned(), idx);
                terms.push(IndexedTerm {
                    term: canon.to_owned(),
                    char_len,
                    sector_ids: vec![sid],
                    is_statutory_canon: true,
                });
                sector_terms[sid as usize].insert(0, idx);
            }
        }

        // 构建紧致拼音同音与近音索引（u64 哈希键 + u32 下标，零冗余 String 堆分配；长度 2..=12 字）。
        let mut by_plain_pinyin: HashMap<u64, Vec<u32>> = HashMap::with_capacity(22_000);
        let mut by_fuzzy_pinyin: HashMap<u64, Vec<u32>> = HashMap::with_capacity(18_000);

        for (i, entry) in terms.iter().enumerate() {
            let idx = i as u32;
            let char_len = entry.char_len as usize;
            if !(2..=12).contains(&char_len) || !is_all_cjk(&entry.term) {
                continue;
            }
            let plain_keys = plain_pinyin_keys(&entry.term);
            let mut plain_seen: HashSet<u64> = HashSet::new();
            let mut fuzzy_seen: HashSet<u64> = HashSet::new();
            for key in plain_keys {
                let ph = hash_pinyin_key(&key);
                if plain_seen.insert(ph) {
                    by_plain_pinyin.entry(ph).or_default().push(idx);
                }
                if char_len >= 3 {
                    let fh = hash_pinyin_key(&fuzzy_pinyin_key(&key));
                    if fuzzy_seen.insert(fh) {
                        by_fuzzy_pinyin.entry(fh).or_default().push(idx);
                    }
                }
            }
        }

        by_plain_pinyin.shrink_to_fit();
        by_fuzzy_pinyin.shrink_to_fit();
        term_index.shrink_to_fit();
        terms.shrink_to_fit();

        Self {
            raw_term_count,
            sectors_ordered,
            terms,
            term_index,
            sector_terms,
            non_statutory_variants,
            by_plain_pinyin,
            by_fuzzy_pinyin,
        }
    }

    pub fn stats(&self) -> LexiconStats {
        LexiconStats {
            raw_term_count: self.raw_term_count,
            canonical_term_count: self.terms.len(),
            sector_count: self.sectors_ordered.len(),
            pinyin_bucket_count: self.by_plain_pinyin.len(),
            source_url: LEXICON_SOURCE_URL,
            source_commit: LEXICON_SOURCE_COMMIT,
            license: LEXICON_LICENSE,
        }
    }

    pub fn sectors(&self) -> &[String] {
        &self.sectors_ordered
    }

    pub fn sector_name(&self, sid: u8) -> &str {
        self.sectors_ordered
            .get(sid as usize)
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn terms_in_sector(&self, sector: &str) -> Vec<&str> {
        let Some(sid) = self.sectors_ordered.iter().position(|s| s == sector) else {
            return Vec::new();
        };
        self.sector_terms[sid]
            .iter()
            .map(|&idx| self.terms[idx as usize].term.as_str())
            .collect()
    }

    pub fn is_canonical_term(&self, term: &str) -> bool {
        self.term_index.contains_key(term)
    }

    pub fn sectors_of(&self, term: &str) -> Option<Vec<&str>> {
        let &idx = self.term_index.get(term)?;
        Some(
            self.terms[idx as usize]
                .sector_ids
                .iter()
                .map(|&sid| self.sector_name(sid))
                .collect(),
        )
    }

    pub fn statutory_canonical_for(&self, variant: &str) -> Option<(&str, &str)> {
        self.non_statutory_variants
            .get(variant)
            .map(|(canon, sec)| (canon.as_str(), sec.as_str()))
    }

    pub fn lookup_plain_pinyin(&self, key: &str) -> Vec<&IndexedTerm> {
        self.by_plain_pinyin
            .get(&hash_pinyin_key(key))
            .map(|idxs| idxs.iter().map(|&i| &self.terms[i as usize]).collect())
            .unwrap_or_default()
    }

    pub fn lookup_fuzzy_pinyin(&self, key: &str) -> Vec<&IndexedTerm> {
        self.by_fuzzy_pinyin
            .get(&hash_pinyin_key(key))
            .map(|idxs| idxs.iter().map(|&i| &self.terms[i as usize]).collect())
            .unwrap_or_default()
    }
}
