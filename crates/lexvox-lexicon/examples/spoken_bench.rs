use lexvox_lexicon::PostProcessor;
use lexvox_store::{LexiconConfig, SpokenPolishStrength};

struct SpokenCase {
    id: &'static str,
    raw: &'static str,
    expected: &'static str,
    filler_count: usize,
}

fn edit_distance(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    let (m, n) = (av.len(), bv.len());
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in dp.iter_mut().enumerate().take(m + 1) {
        row[0] = i;
    }
    for (j, cell) in dp[0].iter_mut().enumerate().take(n + 1) {
        *cell = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(av[i - 1] != bv[j - 1]);
            dp[i][j] = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
        }
    }
    dp[m][n]
}

fn main() {
    // 14 条含典型填充词/口吃叠字/重复短语的法律与办公口语脚本句
    let spoken_cases = [
        SpokenCase {
            id: "SP01",
            raw: "嗯，根据民法典第356条的规定，建设用地使用权转让的，建筑物应当一并处分。",
            expected: "根据民法典第三百五十六条的规定，建设用地使用权转让的，建筑物应当一并处分。",
            filler_count: 1,
        },
        SpokenCase {
            id: "SP02",
            raw: "呃，我我觉得这个案件的诉讼时效已经经过了，应当依法驳回。",
            expected: "我觉得这个案件的诉讼时效已经经过了，应当依法驳回。",
            filler_count: 2,
        },
        SpokenCase {
            id: "SP03",
            raw: "那个，就是说，被告应当在判决生效之日起十日内支付违约金五万元。",
            expected: "被告应当在判决生效之日起十日内支付违约金五万元。",
            filler_count: 2,
        },
        SpokenCase {
            id: "SP04",
            raw: "额本案中，双方在补充协议里约定，这个这个定金不得超过主合同标的额的百分之二十。",
            expected: "本案中，双方在补充协议里约定，这个定金不得超过主合同标的额的百分之二十。",
            filler_count: 2,
        },
        SpokenCase {
            id: "SP05",
            raw: "然后呢，我觉得我觉得原告已经完成了初步举证责任，应当由被告举证反驳。",
            expected: "我觉得原告已经完成了初步举证责任，应当由被告举证反驳。",
            filler_count: 2,
        },
        SpokenCase {
            id: "SP06",
            raw: "嗯，但是但是根据根据合同约定，不可抗力导致的逾期不承担违约责任。",
            expected: "但是根据合同约定，不可抗力导致的逾期不承担违约责任。",
            filler_count: 3,
        },
        SpokenCase {
            id: "SP07",
            raw: "怎么说呢，本所接受法定代表人的委托，就股权转让纠纷出具法律意见书。",
            expected: "本所接受法定代表人的委托，就股权转让纠纷出具法律意见书。",
            filler_count: 1,
        },
        SpokenCase {
            id: "SP08",
            raw: "呃，就就是对方未按期办理房产过户登记，但但并不当然导致合同无效。",
            expected: "就是对方未按期办理房产过户登记，但并不当然导致合同无效。",
            filler_count: 3,
        },
        SpokenCase {
            id: "SP09",
            raw: "其实呢，当事人对已经发生法律效应的判决认为有错误的，可以向上一级人民法院申请在审。",
            expected: "当事人对已经发生法律效力的判决认为有错误的，可以向上一级人民法院申请再审。",
            filler_count: 1,
        },
        SpokenCase {
            id: "SP10",
            raw: "嗯，嗯，买受人已经支付了首期房款人民币一百五十万元，尚欠尾款六十五万元。",
            expected: "买受人已经支付了首期房款人民币一百五十万元，尚欠尾款六十五万元。",
            filler_count: 2,
        },
        SpokenCase {
            id: "SP11",
            raw: "按按劳动合同法第47条的规定，经济补偿按劳动者在本单位工作的年限计算。",
            expected: "按劳动合同法第四十七条的规定，经济补偿按劳动者在本单位工作的年限计算。",
            filler_count: 1,
        },
        SpokenCase {
            id: "SP12",
            raw: "对吧，法院应当在接受财产保全申请后四十八小时内做出裁定。",
            expected: "法院应当在接受财产保全申请后四十八小时内作出裁定。",
            filler_count: 1,
        },
        SpokenCase {
            id: "SP13",
            raw: "被告他他未履行免责条款的提示和明确说明义务，嗯，故该格式条款不成为合同内容。",
            expected: "被告他未履行免责条款的提示和明确说明义务，故该格式条款不成为合同内容。",
            filler_count: 2,
        },
        SpokenCase {
            id: "SP14",
            raw: "那个我觉得就是说本案的标的额较大，应该慎重核对金额和份额。",
            expected: "我觉得本案的标的额较大，应该慎重核对金额和份额。",
            filler_count: 2,
        },
    ];

    // 40 条高风险合法干净句对照组（刻意涵盖「数额/标的额/金额/份额」「仅仅/等等/种种/看看/想想/刚刚/不得不」「那个合同」）
    let clean_guard = [
        "依照中华人民共和国刑法第二百六十四条的规定，盗窃公私财物数额较大的，应当依法追究刑事责任。",
        "双方在补充协议中约定，定金数额不得超过主合同标的额的百分之二十，即人民币八十万元。",
        "本案合同总金额为人民币三百万元，其中定金份额与违约金限额均已在附件列明。",
        "原告请求返还账户余额及超额支付的款项，被告应当全额退还。",
        "这仅仅是程序上的初步审查，并不代表对实体权利义务作出最终认定。",
        "违约责任包括继续履行、采取补救措施、赔偿损失等等。",
        "结合本案种种证据与事实情况，法院依法驳回原告的全部诉讼请求。",
        "我们今天好好看看这份起诉状，再仔细想想庭审答辩策略。",
        "刚刚收到的补充证据已经整理完毕，请大家核对清清楚楚后再提交。",
        "在不可抗力情形下，债务人不得不延期履行合同义务。",
        "那个合同的签署日期为2025年3月18日，双方均已加盖公章。",
        "那个被告在庭审中承认已经收到原告发送的书面催告函。",
        "当事人对自己提出的主张，有责任提供证据，法律条条有据可依。",
        "该地区近年来基础设施建设发展迅速。",
        "被告应当于本判决生效之日起十日内，向原告支付违约金人民币五万元整。",
        "根据中华人民共和国民法典第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。",
        "当事人申请财产保全的，人民法院应当在接受申请后四十八小时内作出裁定。",
        "当事人对已经发生法律效力的判决、裁定，认为有错误的，可以向上一级人民法院申请再审。",
        "未经登记的动产抵押权，不得对抗正常经营活动中已经支付合理价款并取得抵押财产的买受人。",
        "因表见代理订立的合同对被代理人发生效力，相对人构成善意取得的，原权利人不得请求返还原物。",
        "债权人行使撤销权时，债务人与第三人恶意串通无偿转让财产的，应当对不当得利返还承担连带责任。",
        "本案由上海仲裁委员会依法组成仲裁庭，对建设工程施工合同纠纷作出裁决。",
        "法院已于上周向被执行人送达限制消费令及执行通知书。",
        "最高人民法院知识产权法庭维持原判，驳回上诉人关于专利侵权赔偿的全部上诉请求。",
        "本案债权请求权自权利人知道或者应当知道权利受到损害之日起计算，未超过三年诉讼时效期间。",
        "被告应于2024年9月1日至2025年8月31日期间按月支付租金及物业管理费。",
        "如不服本判决，可以在判决书送达之日起十五日内，向本院递交上诉状。",
        "按照劳动合同法第四十七条的规定，经济补偿按劳动者在本单位工作的年限支付。",
        "买受人已通过银行转账方式支付首期房款人民币一百五十万元，尚欠尾款六十五万元未付。",
        "本案案件受理费一万二千六百元，保全申请费五千元，均由被告自行负担。",
        "今天天气非常晴朗，适合下班后去公园散步。",
        "请帮我把这份报告发送给法务部的同事审核。",
        "关于项目的进度安排，我们明天上午十点开会讨论。",
        "这本诗集记录了作者年轻时的旅行经历，很值得细细阅读。",
        "公司财务人员每个月都要核对银行流水与税务申报表。",
        "法官在庭前会议上要求双方就争议焦点发表书面意见。",
        "法律面前人人平等，任何组织和个人都不得有超越宪法和法律的特权。",
        "案件审理过程中往往会出现新的证人证言，需要合议庭审慎甄别。",
        "这份委托代理合同明确约定了代理权限与收费标准。",
        "如双方协商不成，任何一方均可向合同履行地人民法院提起诉讼。",
    ];

    let total_fillers: usize = spoken_cases.iter().map(|c| c.filler_count).sum();
    println!(
        "{:<14} | {:>12} | {:>12} | {:>12} | {:>12}",
        "口语整理档位", "口语集CER", "精确匹配句", "填充/口吃清除", "干净句误改率"
    );
    println!("{}", "-".repeat(74));

    for strength in SpokenPolishStrength::ALL {
        let cfg = LexiconConfig {
            spoken_polish_strength: strength,
            ..LexiconConfig::default()
        };
        let proc = PostProcessor::with_builtin(Vec::new(), Vec::new(), cfg);

        let mut total_ref = 0usize;
        let mut total_ed = 0usize;
        let mut exact = 0usize;
        let mut removed_fillers = 0usize;

        for c in &spoken_cases {
            let res = proc.process(c.raw);
            total_ref += c.expected.chars().count();
            total_ed += edit_distance(c.expected, &res.after_polish);
            if res.after_polish == c.expected {
                exact += 1;
            } else if strength == SpokenPolishStrength::Standard {
                println!("  [{} diff] got={} | exp={}", c.id, res.after_polish, c.expected);
            }
            removed_fillers += res
                .edits
                .iter()
                .filter(|e| e.kind == lexvox_store::EditKind::FillerRemoval)
                .count();
        }

        let mut fp = 0usize;
        let mut fp_examples = Vec::new();
        for &sent in &clean_guard {
            let res = proc.process(sent);
            if res.after_polish != sent {
                fp += 1;
                fp_examples.push((sent, res.after_polish));
            }
        }

        println!(
            "{:<14} | {:>11.2}% | {:>9}/{:<2} | {:>8}/{:<3} ({:>5.1}%) | {:>4}/{:<2} ({:.2}%)",
            strength.label(),
            total_ed as f64 / total_ref as f64 * 100.0,
            exact,
            spoken_cases.len(),
            removed_fillers.min(total_fillers),
            total_fillers,
            removed_fillers.min(total_fillers) as f64 / total_fillers as f64 * 100.0,
            fp,
            clean_guard.len(),
            fp as f64 / clean_guard.len() as f64 * 100.0,
        );
        for (src, dst) in fp_examples {
            println!("  [误改] {src} -> {dst}");
        }
    }
}
