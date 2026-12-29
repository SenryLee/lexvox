use pinyin::ToPinyinMulti;

/// 普通话拼音匹配等级。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PhoneticMatch {
    None,
    /// 近音匹配（平翘舌 z/zh、c/ch、s/sh，前后鼻音 n/ng，边鼻音 l/n 归一化后全等）。
    NearHomophone,
    /// 音节全等（不含声调全等，至少一个音节声调不同）。
    ExactPlain,
    /// 带声调完全同音（每个汉字均存在相同的带调读音，覆盖多音字）。
    ExactToned,
}

/// 判断字符是否为常见 CJK 统一表意文字。
pub fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

/// 返回字符串是否全部由 CJK 汉字组成且非空。
pub fn is_all_cjk(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_cjk)
}

/// 计算纯汉字词条的主读音无调全拼键（如「赠与」→ `"zeng-yu"`）。
pub fn plain_pinyin_key(term: &str) -> Option<String> {
    if !is_all_cjk(term) {
        return None;
    }
    let mut parts = Vec::with_capacity(term.chars().count());
    for multi in term.to_pinyin_multi() {
        let m = multi?;
        let first = m.into_iter().next()?;
        parts.push(first.plain());
    }
    Some(parts.join("-"))
}

/// 计算纯汉字词条的全部合理无调全拼组合（处理多音字，限制组合爆炸上限 8 种）。
pub fn plain_pinyin_keys(term: &str) -> Vec<String> {
    if !is_all_cjk(term) {
        return Vec::new();
    }
    let mut per_char: Vec<Vec<&'static str>> = Vec::new();
    for multi in term.to_pinyin_multi() {
        let Some(m) = multi else {
            return Vec::new();
        };
        let mut uniq = Vec::new();
        for p in m {
            let plain = p.plain();
            if !uniq.contains(&plain) {
                uniq.push(plain);
            }
            if uniq.len() >= 2 {
                break;
            }
        }
        if uniq.is_empty() {
            return Vec::new();
        }
        per_char.push(uniq);
    }

    let mut acc = vec![String::new()];
    for choices in per_char {
        let mut next = Vec::new();
        for prefix in &acc {
            for syl in &choices {
                if next.len() >= 4 {
                    break;
                }
                let mut s = prefix.clone();
                if !s.is_empty() {
                    s.push('-');
                }
                s.push_str(syl);
                next.push(s);
            }
        }
        acc = next;
    }
    acc
}

/// 单个无调音节的近音归一化（平翘舌、前后鼻音、边鼻音）。
pub fn normalize_fuzzy_syllable(syl: &str) -> String {
    let mut s = if let Some(rest) = syl.strip_prefix("zh") {
        format!("z{rest}")
    } else if let Some(rest) = syl.strip_prefix("ch") {
        format!("c{rest}")
    } else if let Some(rest) = syl.strip_prefix("sh") {
        format!("s{rest}")
    } else if let Some(rest) = syl.strip_prefix('l') {
        format!("n{rest}")
    } else {
        syl.to_owned()
    };

    if let Some(stem) = s.strip_suffix("ang") {
        s = format!("{stem}an");
    } else if let Some(stem) = s.strip_suffix("eng") {
        s = format!("{stem}en");
    } else if let Some(stem) = s.strip_suffix("ing") {
        s = format!("{stem}in");
    }
    s
}

/// 将无调全拼键转为近音归一化键（如 `"su-song-shi-xiao"` → `"su-song-si-xiao"`）。
pub fn fuzzy_pinyin_key(plain_key: &str) -> String {
    plain_key
        .split('-')
        .map(normalize_fuzzy_syllable)
        .collect::<Vec<_>>()
        .join("-")
}

/// 比较两个等长纯汉字串的拼音相似度（支持多音字逐字判定）。
pub fn compare_hanzi_phonetics(src: &str, dst: &str) -> PhoneticMatch {
    if src == dst || !is_all_cjk(src) || !is_all_cjk(dst) {
        return PhoneticMatch::None;
    }
    let src_chars: Vec<char> = src.chars().collect();
    let dst_chars: Vec<char> = dst.chars().collect();
    if src_chars.len() != dst_chars.len() {
        return PhoneticMatch::None;
    }

    let mut all_exact_toned = true;
    let mut all_exact_plain = true;
    let mut all_fuzzy = true;

    for (&sc, &dc) in src_chars.iter().zip(dst_chars.iter()) {
        if sc == dc {
            continue;
        }
        let Some(sm) = pinyin::ToPinyinMulti::to_pinyin_multi(&sc) else {
            return PhoneticMatch::None;
        };
        let Some(dm) = pinyin::ToPinyinMulti::to_pinyin_multi(&dc) else {
            return PhoneticMatch::None;
        };

        let s_toned: Vec<&str> = sm.into_iter().map(|p| p.with_tone_num_end()).collect();
        let d_toned: Vec<&str> = dm.into_iter().map(|p| p.with_tone_num_end()).collect();
        let toned_hit = s_toned.iter().any(|st| d_toned.contains(st));
        if !toned_hit {
            all_exact_toned = false;
        }

        let s_plain: Vec<&str> = sm.into_iter().map(|p| p.plain()).collect();
        let d_plain: Vec<&str> = dm.into_iter().map(|p| p.plain()).collect();
        let plain_hit = s_plain.iter().any(|sp| d_plain.contains(sp));
        if !plain_hit {
            all_exact_plain = false;
        }

        let fuzzy_hit = plain_hit
            || s_plain.iter().any(|sp| {
                let sf = normalize_fuzzy_syllable(sp);
                d_plain
                    .iter()
                    .any(|dp| normalize_fuzzy_syllable(dp) == sf)
            });
        if !fuzzy_hit {
            all_fuzzy = false;
            break;
        }
    }

    if all_exact_toned {
        PhoneticMatch::ExactToned
    } else if all_exact_plain {
        PhoneticMatch::ExactPlain
    } else if all_fuzzy {
        PhoneticMatch::NearHomophone
    } else {
        PhoneticMatch::None
    }
}
