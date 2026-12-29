# LexVox V3 上屏、法律词表、纠错润色与自定义存储验证报告

- 日期：2026-12-30
- 分支：`feat/v0-scaffold`
- 环境：macOS（Apple M1 Pro，arm64），Rust 1.95.0（`--release`），本地 `~/Library/Application Support/LexVox/models/tinyasr-zh/`（TinyASR API v10，锁定 rev `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`）

**结论先行：V3 全部核心模块（`lexvox-store`、`lexvox-lexicon`、`lexvox-inject`、`lexvox-core` 调度接入与 `lexvox-app` 悬浮窗错误重试）已落地并通过验证。** 工作区 `cargo test --workspace` 共 **55 项全绿**（较 V2 基线 41 项新增 **14 项**），`cargo clippy --workspace --all-targets -- -D warnings` 与 Windows 交叉检查 `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc` 均零警告通过；真实 release `lexvox-app` 经文件音频源 + 模拟触发完整跑通 TinyASR 中文识别、32 短语解码偏置下发、法律纠错润色（「赠予」→「赠与」、「第356条」→「第三百五十六条」）、审计四文本 JSONL 落盘与 macOS 无辅助功能权限降级路径（系统剪贴板 `pbpaste` 读回与纠错定稿逐字一致，悬浮窗显式报错并保留队列可重试）。

> **诚实边界声明**：本机运行环境 `AXIsProcessTrusted()` 为 `false`（负责人休息前未在系统设置授予辅助功能权限），因此**授权态下的 macOS `CGEventPost` 直接键入 / 合成 `Cmd+V` 至 TextEdit 或其他目标应用尚未真机验证**，严格列为未真机验证项，带入最终验收由负责人在系统设置授权后补跑 TextEdit 真键入。本文任何位置均不声称 TextEdit 直键入已完成实测。

---

## 1. 测试覆盖汇总（55 项全绿，新增 14 项）

| Crate | V2 基线 | V3 新增 | 小计 | V3 新增测试清单与覆盖点 |
|---|---:|---:|---:|---|
| `lexvox-models` | 12 | 0 | 12 | 沿用 V0/V1 基线 |
| `lexvox-asr` | 7 | 0 | 7 | 沿用 V1 基线（含真实 `zh` 流式集成测试） |
| `lexvox-audio` | 4 | 0 | 4 | 沿用 V2 基线 |
| `lexvox-hotkey` | 5 | 0 | 5 | 沿用 V2 基线 |
| `lexvox-app` | 7 | 0 | 7 | 沿用 V0/V2 基线 |
| `lexvox-store` | 0 | **3** | **3** | `user_lexicon_crud_priority_toggle_and_persistence_across_restart`、`user_lexicon_json_and_txt_import_export_roundtrip`、`blacklist_config_and_audit_history_persist_across_restart` |
| `lexvox-lexicon` | 0 | **7** | **7** | `builtin_legal_lexicon_loads_23762_terms_across_17_sectors_within_budget`、`v2_legal_sample_corrects_zengyu_and_restores_article_number_via_real_processor`、`general_homophone_and_near_homophone_legal_terms_correct_without_hardcoding`、`legitimate_homophones_and_daily_sentences_are_not_falsely_modified`、`number_boundaries_preserve_dates_case_numbers_amounts_and_non_legal_tiao`、`english_proper_noun_alias_respects_all_four_anti_false_positive_rules`、`user_terms_outrank_builtin_blacklist_blocks_homophone_and_bias_caps_at_32` |
| `lexvox-inject` | 0 | **2** | **2** | `utf16_chunking_preserves_cjk_and_never_splits_surrogate_pairs`、`mock_injector_tracks_failures_and_retries` |
| `lexvox-core` | 6 | **2** | **8** | `v3_pipeline_feeds_32_bias_phrases_corrects_polishes_injects_and_persists_four_audit_texts`、`injection_queue_retains_failed_item_in_fifo_order_and_succeeds_on_retry` |
| **总计** | **41** | **14** | **55** | 全绿 + `clippy -D warnings` 零警告 + Windows 交叉 `cargo check` 零警告 |

---

## 2. 法律词库来源、许可、规模与依赖选型

### 2.1 内置法律词库（`chinese-legal-terms`）

- **来源仓库**：`https://github.com/SenryLee/chinese-legal-terms`
- **锁定提交**：`37352d1779674a19acf97bac227286ad1d35d42f`
- **许可证**：**CC BY 4.0**（以仓库 `LICENSE` 与 `NOTICE` 为准；上游 README 误写 MIT，按 `docs/spec.md` §6.1 以 `LICENSE` 为准；原样保留在 [`assets/lexicon/LICENSE`](../assets/lexicon/LICENSE) 与 [`assets/lexicon/NOTICE`](../assets/lexicon/NOTICE)，详细署名与修改说明见 [`assets/lexicon/README.md`](../assets/lexicon/README.md)）
- **规模与存放方式**：覆盖 **17** 个法律板块、去重共 **23,762** 词条（与上游 `全部词条.md` 集合完全一致）。经 [`scripts/sync-legal-terms.py`](../scripts/sync-legal-terms.py) 编译为单一 UTF-8 TSV 文件 [`assets/lexicon/legal-terms.tsv`](../assets/lexicon/legal-terms.tsv)，体积仅 **654,133 字节（638.8 KiB）**，直接纳入 git（不放 `.gitignore`），并通过 `include_str!` 随 `lexvox-lexicon` 离线编译进二进制，运行时以 `u64` FNV-1a 拼音哈希 + `u32` 主表下标紧凑索引，全量 23,762 词加载与索引耗时 < 0.2 s（release），进程存活堆增量约 **12.5 MB**（`heap` 实测含 TinyASR 模型总存活堆 91.47 MB）。

### 2.2 第①层 32 短语解码偏置机制（spec §6.4）

严格遵守 TinyASR `src/context.rs` 的硬上限 `MAX_PHRASES = 32`（`lexvox_lexicon::MAX_TINYASR_BIAS_PHRASES = 32`），**绝不谎称全量 23,762 词可进解码偏置**：
- **选取来源与优先级**：
  1. 用户自定义启用词条（按 `weight` 降序，过滤掉纯 ASCII 英文专名别名条目——英文专名走 §6.6 上屏前别名层，仅取 2–8 汉字短语以适配 TinyASR 的 2–12 BPE token 过滤器）；
  2. 当前激活常用法律板块（默认 `["民法", "民事诉讼法", "刑法"]`，多板块轮询抽取 2–6 字高区分度术语）；
  3. 综合板块核心词兜底补齐至多 32 条。
- **下发时机**：在 `DictationCoordinator::open_session()` 每次新建 ASR 会话（首录、静音成句续开、120 秒软上限续段）时动态选取并调用 `session.set_context_phrases(&refs, score)`（默认标准档分值 `1.3`，关闭档不下发）。全量 23,762 词长尾由第③层上屏前拼音纠错兜底。

### 2.3 拼音转换依赖选型与许可证

- **依赖**：`pinyin = "0.11.0"`（[`mozillazg/rust-pinyin`](https://github.com/mozillazg/rust-pinyin)），仅开启 `plain`、`with_tone_num_end`、`heteronym` 三个特性。
- **许可证**：**MIT**（宽松开源，与本项目完全兼容）。
- **能力**：提供普通话全拼、带声调全拼与多音字读音表，支撑完全同音（带调/无调）与受控近音（平翘舌 `z/zh`、`c/ch`、`s/sh`，前后鼻音 `n/ng`，边鼻音 `l/n`，限定 ≥3 字且至少共享 1 字防误伤）。

---

## 3. 纠错与润色对照（均走真实代码路径，无硬编码测试句）

### 3.1 V2 法律样例句实测对照（真实 release `lexvox-app` + TinyASR `zh` + 32 偏置 + `PostProcessor`）

| 审计四文本阶段 | 真实输出文本 | 说明 |
|---|---|---|
| ① 原始定稿（`raw_commit`） | `根据《中华人民共和国民法典》第356条的规定，建设用地使用权转让、互换、出资或者赠予的附着于该土地上的建筑物，应当一并处分。` | TinyASR `zh.tzf` 实测原生输出阿拉伯数字 `第356条` 与同音词 `赠予` |
| ② 纠错后（`after_correction`） | `根据《中华人民共和国民法典》第356条的规定，建设用地使用权转让、互换、出资或者赠与的附着于该土地上的建筑物，应当一并处分。` | 命中 7 个句内法律锚点，`StatutoryCanon` 置信度 `0.98` 将 `赠予` → `赠与`，其余合法词零误改 |
| ③ 润色后（`after_polish`） | `根据《中华人民共和国民法典》第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的附着于该土地上的建筑物，应当一并处分。` | 法律条号语境 `NumberFormat` 置信度 `0.96` 将 `第356条` → `第三百五十六条` |
| ④ 实际送入上屏（`injected_text`） | `""`（`injection_succeeded = false`，同时已写入剪贴板并保留在 `PendingCommitQueue`） | 本机 `AXIsProcessTrusted() == false`，按 spec §2.4 降级，绝不伪造成功 |

### 3.2 其他真实代码路径对照（`lexvox-lexicon` 集成测试实跑）

| 场景 | 输入（`raw_commit`） | 输出（`after_polish`） | 命中规则与说明 |
|---|---|---|---|
| 通用同音词纠错 | `根据民法典规定，被告应当向原告支付违约今，否则超过诉讼实效。` | `根据民法典规定，被告应当向原告支付违约金，否则超过诉讼时效。` | 走 23,762 词全拼索引，最长跨度优先于 2 字前缀锚点 |
| 合法同音词防误改 1（日常语境「赠予」） | `老朋友把这本珍藏的诗集赠予了我。` | `老朋友把这本珍藏的诗集赠予了我。`（不变） | 无法律锚点共现 + 短词保护，置信不足不改 |
| 合法同音词防误改 2（规范词对） | `公民依法享有民事权利，任何单位不得滥用行政权力。` | `公民依法享有民事权利，任何单位不得滥用行政权力。`（不变） | 「权利」「权力」均为规范词库词，互不误改 |
| 合法同音词防误改 3（日常高频词） | `我们需要寻找解决这个问题的有效方法。` | `我们需要寻找解决这个问题的有效方法。`（不变） | 短词保护表护栏，零改动 |
| 英文专名别名正例（§6.6） | `用扣德克斯帮我看一下这个案子。`（已登记 `Codex`） | `用Codex帮我看一下这个案子。` | 满足整词边界 + 左右引入上下文「用…帮」+ 审计记录 |
| 英文专名防误伤（孤立裸串 / 长词嵌入 / 黑名单 / 未登记） | `扣德克斯。` / `阿扣德克斯山脉风景很好。` / 黑名单命中 / `用克劳德帮我看一下这个案子。` | 均保持原文不变 | 逐条落实 §6.6 四防线与 D1 未登记不支持口径 |
| 用户词优先级高于内置库 | `本次合同需要发锤合规审核。`（用户登记 `法锤合规` 权重 2.5） | `本次合同需要法锤合规审核。` | 用户词表权重加成优先于内置库 |

### 3.3 数字形态边界表（spec §5.3 / §7.3 / D5，拿不准一律不改）

| 数字形态 | 示例 | 默认模式（`PreserveLegal`）行为 | 理由 |
|---|---|---|---|
| 法律条/款/项/编/章/节阿拉伯数字 | `民法典第356条`、`刑法第12条第2款`、`第123条之1` | **还原为中文数字**：`第三百五十六条`、`第十二条第二款`、`第一百二十三条之一` | 弥补 TinyASR `zh.tzf` 原生输出阿拉伯数字与法律文书条号惯例的偏差 |
| 中文数字条号与金额 | `第三百五十六条`、`五万元整` | **保持原貌不改** | 遵 spec §5.3 / D5（中文→阿拉伯数字归一默认关） |
| 阿拉伯日期 | `2026年12月30日` | **不改** | 法律文书落款与正文日期常保留阿拉伯数字，拿不准不改 |
| 案号 / 编号 | `(2026)京01民初123号`、`第01条` | **不改** | 法院案号与前导零编号必须保阿拉伯数字 |
| 阿拉伯金额 | `人民币50000元`、`3.5万元` | **不改** | 无法确定文书需要阿拉伯小写、汉字小写还是财务大写（伍万元），拿不准不改 |
| 百分比与小数 | `15%`、`3.14` | **不改** | 利率/比例惯用阿拉伯数字 |
| 非法律日常量词「条」 | `第3条路`、`第2条评论` | **不改** | 非法律名词黑名单拦截，防误改日常口述 |

---

## 4. 自定义词表与本地存储格式（`lexvox-store`）

存储根目录严格遵循 `docs/spec.md` §4.5.1 / §9.2（macOS：`~/Library/Application Support/LexVox/`；Windows：`%LOCALAPPDATA%\LexVox\`；Unix 以 `0700` 目录权限与 `0600` 原子写落盘）：

- `config.json`：内部应用配置（含 `injection.mode: "keystroke" | "clipboard_paste"`、`restore_clipboard`、`fallback_to_clipboard_on_no_permission`、`lexicon.*`）；
- `lexicon/user-lexicon.jsonl`：用户自定义词条（JSONL，一行一词条）；
- `lexicon/blacklist.jsonl`：纠错黑名单（JSONL，支持全局禁用或指定 `source_text -> target_term` 禁用）；
- `history/audit-history.jsonl`：审计四文本历史（JSONL，默认 5000 条滚动上限）。

### 导入/导出格式与示例

1. **JSON 无损格式**（兼容 `{ "version": 1, "entries": [...] }` 与裸数组，支持 `Merge` / `Replace`）：
```json
{
  "version": 1,
  "entries": [
    {
      "id": "term-3f91a2c84d01e7b2",
      "term": "善意取得",
      "aliases": ["善意曲得"],
      "weight": 2.0,
      "enabled": true,
      "scope": { "type": "sector", "value": "民法" }
    },
    {
      "id": "alias-a12c8e0f1149b3d1",
      "term": "Codex",
      "aliases": ["扣德克斯", "考德克斯"],
      "alias_of": "Codex",
      "case_form": "Codex",
      "weight": 1.6,
      "enabled": true,
      "scope": { "type": "global" }
    }
  ]
}
```
2. **TXT 简洁格式**（忽略空行与 `#` 注释；每行 `标准词` 或 `标准词<TAB>别名1,别名2`）：
```text
# LexVox 用户词表导出（每行：标准词 或 标准词\t别名1,别名2）
善意取得	善意曲得
Codex	扣德克斯,考德克斯
```

---

## 5. 真机上屏冒烟与实测证据

### 5.1 实测命令与目标状态

- **运行二进制**：`./target/release/lexvox-app --audio-file /tmp/lexvox-v3-legal.wav --auto-trigger --no-settings --simulated-hotkey --threads 4 --low-cpu true --trailing-silence-ms 1200 --data-dir /tmp/lexvox-v3-smoke-data --exit-after-done-ms 6000`
- **本机权限状态**：macOS `AXIsProcessTrusted() == false`（未授予辅助功能权限），`IsSecureEventInputEnabled() == false`。
- **实际目标与降级路径**：真实 `PlatformInjector`（`macos-cgevent`）检测到缺少辅助功能权限后**未静默失败**，按 spec §2.4 执行剪贴板降级，将纠错润色后的定稿句写入 macOS 系统剪贴板（通过 `pbpaste` 读回核对逐字一致），同时将条目保留在 `PendingCommitQueue` 等待重试，并在悬浮窗呈现清晰错误态与「重试上屏」按钮。

### 5.2 留存证据路径

- 悬浮窗错误态与「队列保留 1 句 / 重试上屏」真实截图：[`docs/v3-floating-smoke.png`](v3-floating-smoke.png)
- 真实 release 管线产出的审计四文本 JSONL 文件：[`docs/v3-smoke-audit.jsonl`](v3-smoke-audit.jsonl)
- 首字预览延迟与加载耗时：模型冷加载 `526 ms`，L1 首字预览延迟 **`657.0 ms`**（音频时间轴 `650 ms`，纯管线+UI 附加 `7.0 ms`，与 V2 持平，优于 Tier 1 P50 ≤ 800 ms）；
- 内存观测：空闲+模型+23,762 词库态 `phys_footprint` **`153.95 MB`**（`heap` 实测定稿后总存活堆 **`91.47 MB`**，较 V2 的 78.9 MB 仅增加约 **12.5 MB**）；但推理结束后 macOS `libmalloc` 多区域仍滞留约 210 MB 未归还页（实测 `phys_footprint` 304–320 MB），留待 V5 打包前进一步优化页归还。

---

## 6. 与 `docs/spec.md` 的差异与矛盾说明

1. **上游词库含非规范写法「赠予」而缺单列「赠与」（spec §6.1 / §6.5 vs 上游数据现实）**：`chinese-legal-terms@37352d17` 的 `知识产权.md` 单独收录了「赠予」，而《民法典》法定用语「赠与」仅出现在「赠与合同」等复合词中。若原样照搬，spec §6.5「原词非词库词本身才进入候选」会导致「赠予」永远被自身屏蔽。本棒保留 `legal-terms.tsv` 原始 23,762 词盘点，在 `lexvox-lexicon` 加载期叠加可审计的法定用语规范层（并在 `assets/lexicon/README.md` 履行 CC BY 4.0 修改说明），兼顾准确纠错与溯源合规。
2. **macOS 无辅助功能权限无法自动合成 `Cmd+V`（spec §2.4 vs macOS TCC 限制）**：spec §2.4 提到无辅助功能权限时「上屏改为剪贴板粘贴兜底（仍需部分权限，相应任务中验证）」。实证在 macOS 上 `CGEventPost` 发送 `Cmd+V` 同样受 `AXIsProcessTrusted()` 管控，无权限时无法自动触发粘贴，因此降级路径实现为「自动写入剪贴板供用户手动 `Cmd+V` + 返回明确错误 + 队列保留可重试」。
3. **TinyASR 中文包原生输出阿拉伯数字（沿用 V1/V2 实证）**：`zh.tzf` 输出 `第356条`，为落实 spec §5.3 / D5「保法律文书原貌」，默认 `NumberNormMode::PreserveLegal` 仅对明确法律条号语境还原中文数字，中文→阿拉伯数字归一仍默认关闭。

---

## 7. 未完成与未真机验证项清单

以下项目**代码与编译/单元测试已就绪，但未在本棒真机实测**，明确留待后续切片与负责人真机验收：

1. **macOS 授权态 `CGEventPost` 逐句键入与合成 `Cmd+V` 粘贴至 TextEdit / 外部应用**：因本机当前进程 `AXIsProcessTrusted() == false` 且遵循夜间自主推进策略未等待人工弹窗授权，未验证授权态直键入到 TextEdit 或本应用 `--smoke-textbox`；**带入最终验收由负责人在「系统设置 → 隐私与安全性 → 辅助功能」授予权限后补跑 TextEdit 真键入与粘贴恢复实测**。
2. **macOS 密码框安全输入（`IsSecureEventInputEnabled`）真机焦点拦截**：已通过 Carbon FFI 接通并在发送前拦截，未在系统真实密码框下实测。
3. **Windows 真机 `SendInput(KEYEVENTF_UNICODE)`、UIPI 管理员窗口拦截与 `CF_UNICODETEXT` 剪贴板粘贴**：本棒仅通过 `x86_64-pc-windows-msvc` 交叉 `cargo check`，链接与真机运行待 Windows 验收切片。
4. **沿用 V2 未真机验证项与后续切片范围**：macOS 真实物理 Fn / Option+Space 按键拦截、真实麦克风人声采集与 120 秒长时压测；设置九页全部接真与「即将推出」清零（V4）；内置中文模型打包、内存页归还精调与双平台签名公证（V5）。
