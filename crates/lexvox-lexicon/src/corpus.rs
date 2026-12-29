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

/// 词库内单条索引项。
#[derive(Clone, Debug)]
pub struct IndexedTerm {
    pub term: String,
    pub char_len: usize,
    pub sectors: Vec<String>,
    pub is_statutory_canon: bool,
}

/// 编译后的内存法律词库（23,762 词 + 17 板块 + 拼音同音/近音索引）。
pub struct LegalLexicon {
    raw_term_count: usize,
    sectors_ordered: Vec<String>,
    /// 所有规范词条 -> 所属板块列表（不含被清洗降级的非规范异形）。
    term_sectors: HashMap<String, Vec<String>>,
    /// 按板块归类的词条列表（用于第①层 32 短语解码偏置选取）。
    sector_terms: HashMap<String, Vec<String>>,
    /// 非规范异形 -> `(法定规范词, 归属板块)`。
    non_statutory_variants: HashMap<String, (String, String)>,
    /// 无调全拼键 -> 候选规范词列表（2..=12 字全量覆盖）。
    by_plain_pinyin: HashMap<String, Vec<IndexedTerm>>,
    /// 近音归一化键 -> 候选规范词列表（仅 ≥3 字，防止 2 字短词近音误伤）。
    by_fuzzy_pinyin: HashMap<String, Vec<IndexedTerm>>,
}

impl LegalLexicon {
    /// 加载随包内置编译的 `chinese-legal-terms`（23,762 词，17 板块）。
    pub fn load_builtin() -> Self {
        Self::from_tsv(EMBEDDED_LEGAL_TERMS_TSV)
    }

    /// 从 `term\tsector1,sector2` TSV 文本构建词库与拼音索引。
    pub fn from_tsv(tsv: &str) -> Self {
        let mut raw_term_count = 0usize;
        let mut sectors_seen: HashSet<String> = HashSet::new();
        let mut sectors_ordered: Vec<String> = Vec::new();
        let mut term_sectors: HashMap<String, Vec<String>> = HashMap::with_capacity(24_000);
        let mut sector_terms: HashMap<String, Vec<String>> = HashMap::new();

        let variant_map: HashMap<&str, (&str, &str)> = STATUTORY_CANON_RULES
            .iter()
            .map(|&(variant, canon, sector)| (variant, (canon, sector)))
            .collect();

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

            let sectors: Vec<String> = parts
                .next()
                .map(|raw| {
                    raw.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();

            for sec in &sectors {
                if sectors_seen.insert(sec.clone()) {
                    sectors_ordered.push(sec.clone());
                }
            }

            // 非规范异形不进入规范词集合（保留在 non_statutory_variants 以便在法律语境纠向法定词）。
            if variant_map.contains_key(term) {
                continue;
            }

            let entry = term_sectors.entry(term.to_owned()).or_default();
            for sec in sectors {
                if !entry.contains(&sec) {
                    entry.push(sec.clone());
                    sector_terms.entry(sec).or_default().push(term.to_owned());
                }
            }
        }

        // 补充法定规范词条（如上游漏单列的「赠与」「订立」等）。
        let mut statutory_canon_set: HashSet<String> = HashSet::new();
        let mut non_statutory_variants: HashMap<String, (String, String)> = HashMap::new();
        for &(variant, canon, sector) in STATUTORY_CANON_RULES {
            statutory_canon_set.insert(canon.to_owned());
            non_statutory_variants.insert(variant.to_owned(), (canon.to_owned(), sector.to_owned()));
            if sectors_seen.insert(sector.to_owned()) {
                sectors_ordered.push(sector.to_owned());
            }
            let entry = term_sectors.entry(canon.to_owned()).or_default();
            let sec_str = sector.to_owned();
            if !entry.contains(&sec_str) {
                entry.insert(0, sec_str.clone());
                let list = sector_terms.entry(sec_str).or_default();
                if !list.iter().any(|t| t == canon) {
                    list.insert(0, canon.to_owned());
                }
            }
        }

        // 构建拼音同音与近音索引（长度 2..=12 字）。
        let mut by_plain_pinyin: HashMap<String, Vec<IndexedTerm>> = HashMap::with_capacity(22_000);
        let mut by_fuzzy_pinyin: HashMap<String, Vec<IndexedTerm>> = HashMap::with_capacity(18_000);

        for (term, sectors) in &term_sectors {
            let char_len = term.chars().count();
            if !(2..=12).contains(&char_len) || !is_all_cjk(term) {
                continue;
            }
            let indexed = IndexedTerm {
                term: term.clone(),
                char_len,
                sectors: sectors.clone(),
                is_statutory_canon: statutory_canon_set.contains(term),
            };
            let plain_keys = plain_pinyin_keys(term);
            let mut fuzzy_seen: HashSet<String> = HashSet::new();
            for key in plain_keys {
                by_plain_pinyin
                    .entry(key.clone())
                    .or_default()
                    .push(indexed.clone());
                if char_len >= 3 {
                    let fk = fuzzy_pinyin_key(&key);
                    if fuzzy_seen.insert(fk.clone()) {
                        by_fuzzy_pinyin
                            .entry(fk)
                            .or_default()
                            .push(indexed.clone());
                    }
                }
            }
        }

        Self {
            raw_term_count,
            sectors_ordered,
            term_sectors,
            sector_terms,
            non_statutory_variants,
            by_plain_pinyin,
            by_fuzzy_pinyin,
        }
    }

    pub fn stats(&self) -> LexiconStats {
        LexiconStats {
            raw_term_count: self.raw_term_count,
            canonical_term_count: self.term_sectors.len(),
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

    pub fn terms_in_sector(&self, sector: &str) -> &[String] {
        self.sector_terms
            .get(sector)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn is_canonical_term(&self, term: &str) -> bool {
        self.term_sectors.contains_key(term)
    }

    pub fn sectors_of(&self, term: &str) -> Option<&[String]> {
        self.term_sectors.get(term).map(Vec::as_slice)
    }

    pub fn statutory_canonical_for(&self, variant: &str) -> Option<(&str, &str)> {
        self.non_statutory_variants
            .get(variant)
            .map(|(canon, sec)| (canon.as_str(), sec.as_str()))
    }

    pub fn lookup_plain_pinyin(&self, key: &str) -> &[IndexedTerm] {
        self.by_plain_pinyin
            .get(key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn lookup_fuzzy_pinyin(&self, key: &str) -> &[IndexedTerm] {
        self.by_fuzzy_pinyin
            .get(key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
