# LexVox 项目状态（PROJECT_STATE）

> 跨对话事实源：任何新对话/新会话动手前先读本文件，再读 `docs/spec.md`（定稿 v1.0）。两文件口径一致，如有冲突以 spec 定稿为准并立即修正本文件。

- 最后更新：2026-12-30
- 当前阶段：**M0 骨架 + V1 TinyASR 接入 + V2 录音/热键/流式预览管线完成**。`lexvox-audio`（`cpal` 麦克风采集 + WAV/合成音频源统一 trait + 10s 环形缓冲）、`lexvox-hotkey`（macOS `CGEventTap` Fn/Option+Space + Windows `WH_KEYBOARD_LL` Right Ctrl 骨架 + Hold-or-Toggle 300ms 状态机 + 键盘探测与模拟触发）、`lexvox-core`（能量 VAD + 预卷/尾音保护 + EOU/1.6s 静音双通道端点 + 120s 软上限无缝续段 + V3 预留待上屏队列）均已落地并接入 `lexvox-app` 五态悬浮窗实时预览（显式区分「预览中」与「已定稿待上屏」）。41 项测试全绿，release app 经文件音频源 + 模拟触发全链跑通（L1 首字 656.0 ms，定稿后稳态 RSS 中位 171.95 MB / `phys_footprint` 116.90 MB）。真实物理 Fn/麦克风人声、目标应用上屏与法律纠错（V3）、设置页全页接真（V4）及内置模型打包/Windows 真机验收（V5）待后续切片推进。详见 [V0 验证报告](docs/v0-verification.md)、[V1 引擎基准报告](docs/v1-benchmark.md) 与 [V2 管线验证报告](docs/v2-pipeline-report.md)。
- 仓库：远程 `lexvox`（GitHub 公开仓），本切片分支 `feat/v0-scaffold`，基于 `main` 的 `a0a5632`。

## 1. 项目概览

法锤语音输入法（LexVox）：Rust 实现、macOS 与 Windows 双平台、**全本地**的实时语音输入工具。不走云端识别；按压/按住触发键说话，悬浮窗实时预览、逐句上屏到当前应用。首版面向法律从业者：集成自有词库 chinese-legal-terms（23,762 词，CC BY 4.0）+ 用户自建词表，法律术语优先识别；支持普通话（内置默认包，断网零下载可用）、粤语、英语（单语种会话经模型文件夹热拔插启用）。

核心口径（定稿，勿在无负责人拍板时更改）：

- 引擎：TinyASR（Rust crate 直连，INT4 模型，锁 rev）。
- 形态：「悬浮窗预览流式 + 逐句上屏、已上屏不回改」；中文包每批约 640ms，步进体感。
- **首版不支持句内中英混杂**；兜底只有句边界语种切换（单活动模型串行换包）与已登记英文专名别名纠错层。未登记句内英文不支持，文案明示。
- 模型热拔插：用户模型文件夹放模型 → 自动发现 → 校验 → 可启用；内置中文模型随安装包封装。
- 内存极小为核心目标：单活动模型常驻，空闲 RSS 目标 ≤80MB（Tier 1），识别中 ≤220MB（真实模型待测）。

## 2. 当前版本与产物

| 产物 | 状态 |
|---|---|
| `docs/spec.md` | **v1.0 定稿**（D1–D10 已拍板，§16 决策记录；含 §4.5 模型热拔插设计） |
| `PROJECT_STATE.md` | 本文件，与 spec 同步 |
| `.gitignore` | 已排除 Cargo 构建目录、`dist/` 打包目录和四类压缩模型数据 |
| `assets/design/` | 首轮美术资产已合入（A/B/C 三稿、macOS/Windows 图标、九页设置 HTML 原型、五态语音图标规格；配色与分工暂定，代码中集中入口便于一处替换） |
| 代码 / Cargo 工程 | §12.1 九个 crate。`lexvox-asr`（TinyASR v10 适配 + `bench_zh`）、`lexvox-models`、`lexvox-audio`（cpal 麦克风 + WAV/合成源 + 重采样 + 环形缓冲）、`lexvox-hotkey`（macOS CGEventTap / Win WH_KEYBOARD_LL 骨架 + 状态机 + 探测/模拟接口）、`lexvox-core`（VAD/双通道端点/120s 续段/待上屏队列/运行时）与 `lexvox-app`（五态悬浮窗实时预览 + 自动加载活动模型 + 托盘/九页设置窗）均已实现；`lexvox-inject`、`lexvox-lexicon`、`lexvox-store` 待 V3/V4 接入 |
| 开发用 `zh` 模型（本机用户目录，未进 git） | 已从 HF `TelegramMessenger/TinyASR`（rev `0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`）下载全套 4 文件（压缩 43.78 MB / 解压 57.31 MB）至 `~/Library/Application Support/LexVox/models/tinyasr-zh/`，附 `manifest.json` 与 `SHA256SUMS`（详细 sha256 与许可证见 `docs/v1-benchmark.md`）；内置进安装包留待后续打包切片 |
| `docs/v1-benchmark.md` | V1 实测报告：引擎/模型校验、参数量（74.56M）、`zh-Hans` 178 个 ASCII 子词核查、首字/RTF/RSS 数据与 4 句 TTS 法律句对照 |
| `docs/v2-pipeline-report.md` | V2 实测报告：41 项测试汇总、文件音频端到端冒烟对照、首字延迟 656.0 ms 与稳态 RSS 171.95 MB 数据、预览/定稿双态截图（`docs/v2-floating-preview.png`、`docs/v2-floating-finalized.png`）与未真机验证清单 |
| macOS 安装包（`dist/`，未进 git） | 已通过 `scripts/package-macos.sh` 生成 `dist/LexVox.app`、`dist/LexVox-0.1.0-macos-arm64.dmg`、`dist/LexVox-0.1.0-macos-arm64.zip`（Bundle ID `com.lexvox.app`，显示名 `LexVox`）；**仅 ad-hoc 本地签名、未经 Developer ID 公证，换机分发前需正规签名** |

## 3. 决策记录摘要（全文见 spec §16）

| # | 决策 | 定稿 |
|---|---|---|
| D1 | 混说 | 首版不支持句内混杂；双包拼接 / SenseVoice 主引擎 / 混合定稿 / sherpa 双语 Zipformer 均已评估否决；兜底＝句边界切换 + 已登记专名别名纠错 |
| D2 | 触发键 | mac 默认 Fn + 备用键，Win 默认 Right Ctrl；首启键盘事件检测，不可用一键改键 |
| D3 | 模型驻留 | 单活动模型常驻，默认中文包；切换＝校验→加载→冒烟→原子切换→卸载，失败回滚 |
| D4+D9 | 上屏 | 预览流式 + 逐句上屏、已上屏不回改；明示 640ms 步进体感 |
| D5 | 润色 | 不接大模型；仅规则润色 + 可选本地 hook（默认关）；数字归一默认关保文书原貌 |
| D6 | GUI | egui 首版；V0 内置空壳 RSS 实测门禁，超预算重评选型 |
| D7 | 缓存 | 录音缓存默认关；自开后可自定义目录与五维清理规则 |
| D8 | 时长 | 单次软上限 120 秒、默认自动续段，设置可改 |
| D10 | 模型分发 | 安装包内置默认中文全套零下载可用；其他模型走热拔插文件夹；应用内校验下载仅补充路径（用户目录 > 内置 > 下载中） |

无未决拍板项。残余为实测项（不阻塞开工）：参数量、zh 词表 ASCII 含否、流式 vs 二遍 CER 差距、egui 空壳 RSS、cpal 低延迟表现——均已排入任务队列对应任务。

## 4. 里程碑

| 里程碑 | 内容 | 出口条件 |
|---|---|---|
| M0 门禁 | 工程骨架 + 模型加载器骨架（L1）+ egui 空壳内存门禁（G1） | 双平台构建绿；加载器夹具用例过；RSS 结论落盘 |
| M1 可行性 | 基准程序（V1）+ 词表流水线与偏置探顶（V2） | §13 实测列回填；§6.4 路线定稿 |
| M2 最小闭环 | 采集状态机（V3）→ 模型大厅（V4）→ 上屏闭环（V5）→ 后处理全链（V6） | 单平台端到端：说话→预览→逐句上屏→历史可查 |
| M3 双平台打磨 | 续段与句边界切换（V7）、历史缓存（V8）、兼容矩阵与签名（V9） | spec §1.6 全验收（含 A7 热拔插/断网首启） |
| M4 发布 | 安装包（含内置中文模型）双平台发布 | §4.5.6 发布门禁全核、断网首启冒烟复核 |

## 5. Coding Write 任务队列（与 spec §15 一字对应）

| # | 任务 | 依赖 | 验收标准 | 量 |
|---|---|---|---|---|
| L1 | 模型加载器（最前置）：目录扫描、清单校验与原因码、稳定等待、切换/回滚管线（spec §4.5.2–4.5.4），夹具包先行 | V0 | spec §14.4 用例 2/3/4 夹具通过；原因码文案齐全 | L |
| G1 | egui 空壳内存门禁（最前置）：托盘+悬浮窗空壳双平台测稳态 RSS | V0 | 对照 spec §13 达标则 egui 定版；超标触发选型重评并落盘结论 | M |
| V0 | 工程骨架：workspace + 平台 trait 定版 + CI 双平台构建 + 内置模型打包脚本（清单/校验和） | — | 双平台构建绿；内置中文包加载冒烟；空壳可启 | M |
| V1 | 可行性基准：chunk 首字、RTF、greedy vs 二遍 CER 差距、内存、参数计数、zh 词表 ASCII 核查 | V0 | 基准报告回填 spec §13 | M |
| V2 | 词表流水线：23,762 词构建脚本（锁 commit）+ 偏置 32 短语探顶实验 | V1 | spec §6.4 路线定稿；资源可复现构建 | M |
| V3 | 采集与状态机：cpal + 环形缓冲 + 触发状态机 + 首次键盘检测 + 悬浮窗预览 | V0 | 无上屏预览闭环；spec §2 用例过 | L |
| V4 | 模型大厅接线：模型列表/打开文件夹/重新扫描/启用切换，与真实三包联调 | L1,V3 | spec §14.4 用例 1/5/6（真实包）通过 | M |
| V5 | 最小上屏闭环：双平台逐句键入 + 权限引导 | V2,V3 | spec §11.4 矩阵首轮过半 | L |
| V6 | 后处理全链：纠错/别名/数字/口头语/段落 + 审计四文本 | V2,V5 | 误伤率达标；已登记专名组通过线（≥90%）达标 | M |
| V7 | 时长守卫与自动续段、句边界语种切换（串行换包） | V3,V5 | spec §8 用例过；拼接无丢字抽测 | M |
| V8 | 历史与缓存（默认关缓存、五维清理、单条删） | V4 | spec §9 用例过 | M |
| V9 | 双平台打磨：签名公证、Win 签名、兼容矩阵全过、性能回归进 CI、§4.5.6 发布门禁全核 | V5–V8 | spec §1.6 全验收 | L |
| V10 | 发布准备：双平台安装包（含内置模型）、署名页、断网首启复核 | V9 | 断网首启冒烟通过 | S |

## 6. 构建与测试入口

在工作区根目录执行。

- 构建和启动空壳用 `cargo build --release`、`cargo run --release -p lexvox-app`。关闭设置窗后可从托盘或悬浮窗重新打开，从托盘退出；右键悬浮窗或在「聆听」页可预览五态视觉。
- macOS 本地打包用 `./scripts/package-macos.sh`（产出 `dist/LexVox.app`、`dist/LexVox-0.1.0-macos-arm64.dmg`、`dist/LexVox-0.1.0-macos-arm64.zip`，仅 ad-hoc 本地签名）。
- 运行全部测试用 `cargo test`（当前共 41 项：加载器 12 项 + 应用 7 项 + `lexvox-asr` 7 项 + `lexvox-audio` 4 项 + `lexvox-hotkey` 5 项 + `lexvox-core` 6 项；无本地 `zh` 模型时真模型集成测试自动优雅跳过，存在模型时全量真跑）。
- 端到端文件音频冒烟用 `cargo build --release -p lexvox-app && ./target/release/lexvox-app --audio-file <16k.wav> --auto-trigger --no-settings --simulated-hotkey`。
- 运行 V1 中文流式基准用 `cargo run --release -p lexvox-asr --example bench_zh -- --threads 8 --low-cpu --repeats 5`（默认读取 `~/Library/Application Support/LexVox/models/tinyasr-zh`，亦可用 `--model-dir` 或 `LEXVOX_MODEL_DIR` 指定）。
- macOS 交叉检查用 `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`，需要先安装该 Rust 目标。Windows 链接、打包与运行均待真机验证。

## 7. 风险与下一步

当前风险：
- 目标应用真实上屏与回改策略（V3）、法律词表偏置与同音/别名纠错（V3）、设置页全页接真与首次改键引导界面（V4）、内置中文模型封进安装包与双平台公证签名（V5）均尚未接入；设置窗目前仅「识别与模型」目录扫描及「聆听」页管线状态/模拟触发为真实逻辑。
- V2 未真机验证项：macOS 真实物理 Fn / Option+Space 按键拦截、真实麦克风人声采集与长时压测、Windows 真机 WASAPI / `WH_KEYBOARD_LL` 与 Tier 2 RSS 均代码就绪待真机实测（本棒以文件音频源 + 模拟触发验收完整应用管线）。
- V1/V2 实测口径提示：`zh.tzf` 无 `eou_head.*`（V2 已启用 1.6 s 能量 VAD 静音兜底 + `finish()` 双保险）；为守住 §13 Tier 1 RTF ≤ 0.30 目标，V2 默认 `low_cpu=true`（实测首字预览 656.0 ms、稳态 RSS 中位 171.95 MB / `phys_footprint` 116.90 MB）；`zh.tzf` 原生输出阿拉伯数字，法律中文数字格式需后续后处理层反向转换；上游 `tinyasr` git 仓库约 1.9 GB，后续 CI 需 vendor 化。
- `yue`/`en-es-it-pt` 包未下载（按切片边界不下载无关模型），三包对比与 §14.2 真人录音正式 CER 留待后续任务。
- macOS 安装包目前仅 ad-hoc 本地签名、未经 Developer ID 签名与公证，仅限本机验证，换机分发前需正规签名。

下一步推进 V3 切片（目标应用合成键入/粘贴上屏、法律词表 23,762 词偏置与同音/别名纠错、审计四文本）与 V4 设置全页接真。
