use lexvox_store::{AuditEdit, EditKind, NumberNormMode};

/// 法律条号语境线索：用于确认 `第N条/款/项/编/章/节` 处于法律/法规/合同条文语境。
const LEGAL_ARTICLE_CONTEXT_CUES: &[&str] = &[
    "法典", "民法", "刑法", "诉讼法", "宪法", "公司法", "劳动法", "合同法", "法律", "法规",
    "条例", "司法解释", "规定", "依据", "根据", "依照", "违反", "适用", "判决", "裁定", "仲裁",
    "合同", "协议", "条款", "条文", "细则", "办法", "章程", "之规定",
];

/// 明确非法律条号的后缀名词（例如「第3条路」「第2条评论」不得误改）。
const NON_LEGAL_TIAO_FOLLOWERS: &[&str] = &[
    "路", "街", "道", "河", "江", "船", "鱼", "狗", "猫", "裤", "裙", "巾", "线", "绳", "腿",
    "评论", "消息", "短信", "微博", "朋友圈", "动态", "视频", "新闻", "建议", "理由", "路线",
    "公交", "地铁", "航线",
];

/// 法律条号紧随的典型后续边界字符（如「第356条的规定」「第12条，」）。
const LEGAL_ARTICLE_FOLLOW_CHARS: &[char] = &[
    '的', '之', '规', '明', '指', '所', '至', '、', '，', '。', '；', '：', '）', ')', '》', '」',
    '”', ' ', '和', '与', '及', '或', '第', '中', '称', '载',
];

/// 按 `NumberNormMode` 处理文本数字形态（spec §5.3 / §7.3 / §16 D5）。
///
/// 边界原则（拿不准的不改）：
/// - `PreserveLegal`（默认）：
///   - **还原**：TinyASR 输出的法律条号阿拉伯数字（如 `第356条` → `第三百五十六条`、`第12条第2款` → `第十二条第二款`、`第123条之1` → `第一百二十三条之一`）；
///   - **保留原貌不改**：日期（`2026年12月30日`）、案号（`(2026)京01民初123号`、`第123号`）、金额（`50000元`/`5万元`/`五万元整`）、百分比与小数（`15%`/`3.14`）、电话/证件号、非法律语境的 `第3条路`/`第2条评论`。
/// - `Off`：完全直通。
/// - `ArabicDigits`（可选开关，默认关）：将中文数字条号（如 `第三百五十六条`）归一为 `第356条`。
pub fn format_numbers(
    text: &str,
    mode: NumberNormMode,
    has_legal_anchors: bool,
    edits: &mut Vec<AuditEdit>,
) -> String {
    match mode {
        NumberNormMode::Off => text.to_owned(),
        NumberNormMode::PreserveLegal => restore_legal_article_numbers(text, has_legal_anchors, edits),
        NumberNormMode::ArabicDigits => normalize_chinese_article_numbers(text, edits),
    }
}

fn restore_legal_article_numbers(
    text: &str,
    has_legal_anchors: bool,
    edits: &mut Vec<AuditEdit>,
) -> String {
    let sentence_has_legal_cue = has_legal_anchors
        || LEGAL_ARTICLE_CONTEXT_CUES
            .iter()
            .any(|cue| text.contains(cue));

    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;

    while i < chars.len() {
        let (start_byte, ch) = chars[i];
        if ch == '第' {
            // 尝试解析 第<1..=4位阿拉伯数字><条|款|项|编|章|节>[之<1..=2位数字>]
            let mut j = i + 1;
            let num_start = j;
            while j < chars.len() && chars[j].1.is_ascii_digit() {
                j += 1;
            }
            let digit_count = j - num_start;
            if (1..=4).contains(&digit_count) && j < chars.len() {
                let unit = chars[j].1;
                if matches!(unit, '条' | '款' | '项' | '编' | '章' | '节') {
                    let digit_slice = &text[chars[num_start].0..chars[j].0];
                    // 拒绝前导 0（如 第01条 可能是编号而非中文条号）
                    if !digit_slice.starts_with('0')
                        && let Ok(num_val) = digit_slice.parse::<u32>()
                        && (1..=9999).contains(&num_val)
                    {
                        let mut end_idx = j + 1;
                        let mut sub_num: Option<u32> = None;

                        // 可选支持 `之<1..=2位数字>`（如 `第123条之1` → `第一百二十三条之一`）
                        if end_idx + 1 < chars.len() && chars[end_idx].1 == '之' {
                            let sub_start = end_idx + 1;
                            let mut k = sub_start;
                            while k < chars.len() && chars[k].1.is_ascii_digit() {
                                k += 1;
                            }
                            let sub_digits = k - sub_start;
                            if (1..=2).contains(&sub_digits) {
                                let sub_end_byte = if k < chars.len() {
                                    chars[k].0
                                } else {
                                    text.len()
                                };
                                let sub_slice = &text[chars[sub_start].0..sub_end_byte];
                                if !sub_slice.starts_with('0')
                                    && let Ok(v) = sub_slice.parse::<u32>()
                                    && (1..=99).contains(&v)
                                {
                                    sub_num = Some(v);
                                    end_idx = k;
                                }
                            }
                        }

                        let end_byte = if end_idx < chars.len() {
                            chars[end_idx].0
                        } else {
                            text.len()
                        };
                        let rest = &text[end_byte..];

                        let blocked_by_non_legal_noun = unit == '条'
                            && NON_LEGAL_TIAO_FOLLOWERS
                                .iter()
                                .any(|bad| rest.starts_with(bad));
                        let good_follower = rest.is_empty()
                            || rest
                                .chars()
                                .next()
                                .is_some_and(|c| LEGAL_ARTICLE_FOLLOW_CHARS.contains(&c));

                        // 仅在明确无非法律名词冲突，且具备法律语境（或紧跟法条语法边界的 条/款/项）时还原
                        let allowed = !blocked_by_non_legal_noun
                            && (sentence_has_legal_cue
                                || (matches!(unit, '条' | '款' | '项') && good_follower));

                        if allowed {
                            let orig = &text[start_byte..end_byte];
                            let mut replacement =
                                format!("第{}{}", u32_to_chinese_numeral(num_val), unit);
                            if let Some(sub) = sub_num {
                                replacement.push('之');
                                replacement.push_str(&u32_to_chinese_numeral(sub));
                            }
                            edits.push(AuditEdit {
                                kind: EditKind::NumberFormat,
                                source: orig.to_owned(),
                                target: replacement.clone(),
                                confidence: if sentence_has_legal_cue { 0.96 } else { 0.85 },
                                reason: "法律条号阿拉伯数字还原为文书中文数字（spec §5.3/D5）"
                                    .to_owned(),
                            });
                            out.push_str(&replacement);
                            i = end_idx;
                            continue;
                        }
                    }
                }
            }
        }
        out.push(ch);
        i += 1;
    }

    out
}

fn normalize_chinese_article_numbers(text: &str, edits: &mut Vec<AuditEdit>) -> String {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;

    while i < chars.len() {
        let (start_byte, ch) = chars[i];
        if ch == '第' {
            let mut j = i + 1;
            let num_start = j;
            while j < chars.len() && is_chinese_numeral_char(chars[j].1) {
                j += 1;
            }
            if j > num_start && j < chars.len() {
                let unit = chars[j].1;
                if matches!(unit, '条' | '款' | '项' | '编' | '章' | '节') {
                    let cn_slice = &text[chars[num_start].0..chars[j].0];
                    if let Some(val) = chinese_numeral_to_u32(cn_slice) {
                        let end_idx = j + 1;
                        let end_byte = if end_idx < chars.len() {
                            chars[end_idx].0
                        } else {
                            text.len()
                        };
                        let orig = &text[start_byte..end_byte];
                        let replacement = format!("第{val}{unit}");
                        edits.push(AuditEdit {
                            kind: EditKind::NumberFormat,
                            source: orig.to_owned(),
                            target: replacement.clone(),
                            confidence: 0.92,
                            reason: "用户开启中文数字→阿拉伯数字归一（spec §7.3）".to_owned(),
                        });
                        out.push_str(&replacement);
                        i = end_idx;
                        continue;
                    }
                }
            }
        }
        out.push(ch);
        i += 1;
    }

    out
}

/// 将 `1..=9999` 转为标准中文法律数字（如 `10`→`十`，`11`→`十一`，`105`→`一百零五`，`356`→`三百五十六`）。
pub fn u32_to_chinese_numeral(n: u32) -> String {
    const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    if n == 0 {
        return "零".to_owned();
    }
    let thousands = (n / 1000) as usize;
    let hundreds = ((n / 100) % 10) as usize;
    let tens = ((n / 10) % 10) as usize;
    let ones = (n % 10) as usize;

    let mut out = String::new();
    let mut need_zero = false;

    if thousands > 0 {
        out.push(DIGITS[thousands]);
        out.push('千');
    }

    if hundreds > 0 {
        out.push(DIGITS[hundreds]);
        out.push('百');
    } else if thousands > 0 && (tens > 0 || ones > 0) {
        need_zero = true;
    }

    if tens > 0 {
        if need_zero {
            out.push('零');
            need_zero = false;
        }
        // 10..19 省去首字「一」（如「第十五条」而非「第一十五条」），但「一百一十五」保留「一」
        if !(tens == 1 && thousands == 0 && hundreds == 0) {
            out.push(DIGITS[tens]);
        }
        out.push('十');
    } else if (thousands > 0 || hundreds > 0) && ones > 0 {
        need_zero = true;
    }

    if ones > 0 {
        if need_zero {
            out.push('零');
        }
        out.push(DIGITS[ones]);
    }

    out
}

fn is_chinese_numeral_char(c: char) -> bool {
    matches!(
        c,
        '零' | '〇' | '一' | '二' | '两' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千'
    )
}

fn chinese_numeral_to_u32(s: &str) -> Option<u32> {
    let mut total: u32 = 0;
    let mut current: u32 = 0;
    let mut has_digit = false;
    for ch in s.chars() {
        match ch {
            '零' | '〇' => {
                has_digit = true;
            }
            '一' => {
                current = 1;
                has_digit = true;
            }
            '二' | '两' => {
                current = 2;
                has_digit = true;
            }
            '三' => {
                current = 3;
                has_digit = true;
            }
            '四' => {
                current = 4;
                has_digit = true;
            }
            '五' => {
                current = 5;
                has_digit = true;
            }
            '六' => {
                current = 6;
                has_digit = true;
            }
            '七' => {
                current = 7;
                has_digit = true;
            }
            '八' => {
                current = 8;
                has_digit = true;
            }
            '九' => {
                current = 9;
                has_digit = true;
            }
            '十' => {
                let mult = if current == 0 { 1 } else { current };
                total += mult * 10;
                current = 0;
                has_digit = true;
            }
            '百' => {
                if current == 0 {
                    return None;
                }
                total += current * 100;
                current = 0;
            }
            '千' => {
                if current == 0 {
                    return None;
                }
                total += current * 1000;
                current = 0;
            }
            _ => return None,
        }
    }
    if !has_digit {
        return None;
    }
    total += current;
    (1..=9999).contains(&total).then_some(total)
}
