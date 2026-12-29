# LexVox 项目状态（PROJECT_STATE）

> 跨对话事实源：任何新对话/新会话动手前先读本文件，再读 `docs/spec.md`（定稿 v1.0）。两文件口径一致，如有冲突以 spec 定稿为准并立即修正本文件。

- 最后更新：2026-12-30
- 应用版本：**`0.1.1`**（workspace 单一来源，见 `Cargo.toml` 与 `CHANGELOG.md`）
- 当前阶段：**V0–V5 全部开发与本机自动化/隔离环境验收收口完成（macOS arm64 开箱内置中文模型包已产出并验通；真机硬件/授权态与 Windows 真机待补验）**。`LexVox.app` 已按 `docs/spec.md` §4.5 内置已校验 `tinyasr-zh` 全套 4 文件（43.78 MB，复制前后 SHA-256 与 V1 逐字一致，附 `manifest.json`、`SHA256SUMS`、`build-manifest.json` 与 `licenses/`），经 ad-hoc 深度签名校验后生成 `dist/LexVox-0.1.1-macos-arm64.dmg`（49.52 MB）与 `dist/LexVox-0.1.1-macos-arm64.zip`（48.06 MB），旧版 `0.1.0` 产物保留未覆盖。全工作区 **71 项测试全绿**、`clippy -D warnings` 零警告、`x86_64-pc-windows-msvc` 交叉检查零警告、「待推出」检索零命中；已完成两轮隔离 `HOME` 干净环境启动验收（拷贝 `.app` 与从 `0.1.1` `.dmg` 解包启动均零用户模型直接加载内置中文包为活动模型）、单字节篡改内置模型拒绝不崩溃实测及 V2/V3 法律句文件音频端到端冒烟（L1 `658.0 ms`，审计四文本落盘）。详见 [V0 验证报告](docs/v0-verification.md)、[V1 引擎基准报告](docs/v1-benchmark.md)、[V2 管线验证报告](docs/v2-pipeline-report.md)、[V3 上屏与法律纠错报告](docs/v3-inject-lexicon-report.md)、[V4 设置全页接真报告](docs/v4-settings-report.md) 与 [V5 打包与验收报告](docs/v5-release-report.md)。
- 仓库：远程 `lexvox`（GitHub 公开仓），当前分支 `feat/v0-scaffold`（仅本地提交，未 push），基于 `main` 的 `a0a5632`。

## 1. 项目概览

法锤语音输入法（LexVox）：Rust 实现、macOS 与 Windows 双平台、**全本地**的实时语音输入工具。不走云端识别；按压/按住触发键说话，悬浮窗实时预览、逐句上屏到当前应用。首版面向法律从业者：集成自有词库 chinese-legal-terms（23,762 词，CC BY 4.0）+ 用户自建词表，法律术语优先识别；支持普通话（内置默认包，断网零下载可用）、粤语、英语（单语种会话经模型文件夹热拔插启用）。

核心口径（定稿，勿在无负责人拍板时更改）：

- 引擎：TinyASR（Rust crate 直连，INT4 模型，锁 rev `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`，API v10）。
- 形态：「悬浮窗预览流式 + 逐句上屏、已上屏不回改」；中文包每批约 640ms，步进体感。
- **首版不支持句内中英混杂**；兜底只有句边界语种切换（单活动模型串行换包）与已登记英文专名别名纠错层。未登记句内英文不支持，文案明示。
- 模型热拔插：用户模型文件夹放模型 → 自动发现 → 校验 → 可启用；默认中文模型随安装包封装；来源优先级遵 spec §4.4 / §4.5.1 为 **用户目录有效模型 > 内置模型**，无效或缺失用户包不阻挡内置回退。
- 内存极小为核心目标：单活动模型常驻，空闲 RSS 目标 ≤80MB（Tier 1 实测中位 38.90 MB），识别中 ≤220MB（Tier 1 文件音频稳态 156.9–185.9 MB）。

## 2. 功能完成度与验证状态矩阵（V5 收口态）

状态口径严格区分三类：**已实现并实测** / **代码就绪未真机验** / **待负责人在早上补验**。

| 模块 / 功能 | 状态 | 依据与说明 |
|---|---|---|
| 9-crate Rust workspace 与平台抽象（`v0.1.1`） | **已实现并实测** | 71 项测试全绿、`clippy -D warnings` 零警告、`x86_64-pc-windows-msvc` 交叉检查零警告 |
| 模型加载器、清单校验、9 原因码、慢拷贝稳定等待与回滚（`lexvox-models`） | **已实现并实测** | 14 项夹具与内置测试通过 + 隔离 HOME 单字节篡改实机拒绝不崩溃（`docs/v5-tampered-builtin-models.png`） |
| TinyASR API v10 直连与中文流式识别（`lexvox-asr`） | **已实现并实测** | Apple M1 Pro `low_cpu=true` 流式 RTF `0.1189–0.2040`，L1 `656–659 ms`（TTS 法律句基准与冒烟） |
| 内置中文模型打包进 `LexVox.app` + 干净环境开箱加载（V5） | **已实现并实测** | `scripts/package-macos.sh` 前后 SHA-256 核验、缺模型 fail-fast；拷贝 `.app` 与 `.dmg` 解包双场景隔离 HOME 加载 `builtin=true`（`docs/v5-clean-home-models.png`） |
| 法律词库（23,762 词 / 17 板块）、32 短语偏置、同音/别名纠错与条号还原（`lexvox-lexicon`） | **已实现并实测** | 7 项集成测试 + 文件音频端到端冒烟实测「赠予→赠与」「第356条→第三百五十六条」与日常句零误改 |
| 持久化存储、损坏配置恢复、五维缓存清理、审计四文本与脱敏日志（`lexvox-store`） | **已实现并实测** | 7 项集成测试覆盖全页配置、V3→V4 迁移、四类缓存清理、TXT/JSON 行级导入报错与脱敏导出 |
| 设置窗口九页 37 项全接真、五态悬浮窗与原生托盘（`lexvox-app`） | **已实现并实测** | 「即将推出」零命中；V4 四页实机截图 + V5 干净环境模型页/悬浮窗截图；未授权启动零阻塞 |
| 无权限降级写剪贴板与悬浮窗队列重试（`lexvox-inject` + `lexvox-core`） | **已实现并实测** | `AXIsProcessTrusted()==false` 下实测写入系统剪贴板（`pbpaste` 逐字一致）、报错留队列与审计落盘 |
| 录音软上限 120s 自动续段、静音兜底与本地转写脚本（`lexvox-core`） | **已实现并实测** | 14 项管线单测覆盖 120s 模拟续段、1.6s 静音成句、Esc 取消与 hook 超时回退（真人长时收音见下） |
| **macOS 授权态 `CGEventPost` 直键入 TextEdit（及合成 `Cmd+V` 粘贴恢复）** | **待负责人在早上补验** | 代码与 `MockInjector` 测试就绪；本机未授辅助功能权限，须授权后在 TextEdit 真机实测 |
| **macOS 密码框拦截行为（`IsSecureEventInputEnabled`）** | **待负责人在早上补验** | Carbon FFI 拦截已接入 `PlatformInjector`，待真实系统密码框焦点下实测 |
| **macOS 真实物理 Fn / Option+Space 按键拦截与首次探测** | **待负责人在早上补验** | `CGEventTap` 与 `KeyboardProbe` 已接通并通过状态机单测，待实体苹果/第三方键盘真机实测 |
| **真实人声麦克风采集与长时录音测试** | **待负责人在早上补验** | `CpalMicSource` CoreAudio 采集与权限守卫已落地，待真人收音、120s 长时口述、蓝牙切换及 §14.2 正式 CER 采样 |
| **macOS 登录重启触发 LaunchAgent 开机启动** | **待负责人在早上补验** | `~/Library/LaunchAgents/com.lexvox.app.plist` 写删回读已通过单测，待真实登录重启触发验证 |
| **Windows 真机运行与安装（WASAPI / `WH_KEYBOARD_LL` / `SendInput` / UIPI / HKCU Run）** | **代码就绪未真机验** | 仅通过 `x86_64-pc-windows-msvc` 交叉编译检查（零警告），尚未在 Windows 真机链接、打包与运行，**不声称 Windows 可用** |
| Apple Developer ID 正式签名与公证 / 粤语与英语包真机热拔插 | **代码就绪未真机验** | 当前仅本地 ad-hoc 签名；热拔插加载器已过 14 项夹具测，真实 `yue`/`en-es-it-pt` 包未下载联调 |

## 3. 当前版本与产物

| 产物 | 状态 |
|---|---|
| `docs/spec.md` | **v1.0 定稿**（D1–D10 已拍板，V5 未修改） |
| `PROJECT_STATE.md` | 本文件，已更新至 V5 完成态 |
| `CHANGELOG.md` | 已新建，按 SemVer 归纳 `0.1.0`（V0–V4）与 `0.1.1`（V5）完成能力与已知限制 |
| `.gitignore` | 已排除 Cargo `/target/`、`dist/` 打包目录及四类压缩模型权重（`*.tzf.gz`/`*.onnx.gz`/`*.bin.gz`/`*.tpar.gz`） |
| `assets/design/` | 美术资产与图标（V5 未修改） |
| `assets/lexicon/` | `chinese-legal-terms@37352d17` 编译产物（23,762 词 / 17 板块 / CC BY 4.0 `LICENSE` & `NOTICE`） |
| 代码 / Cargo 工程 | 9 个 crate 统一升至 `v0.1.1`，71 项测试全绿，零 clippy/交叉编译警告 |
| 本机开发模型缓存（未进 git） | `~/Library/Application Support/LexVox/models/tinyasr-zh/`（HF `TelegramMessenger/TinyASR@0b8ad96c`，4 文件 43.78 MB），作为 `scripts/package-macos.sh` 默认输入源 |
| `docs/v0–v5` 验证报告与截图 | `v0-verification.md`、`v1-benchmark.md`、`v2-pipeline-report.md`、`v3-inject-lexicon-report.md`、`v4-settings-report.md`、`v5-release-report.md`（含 `v5-clean-home-models.png`、`v5-clean-home-floating.png`、`v5-tampered-builtin-models.png`） |
| macOS `v0.1.1` 新产物（`dist/`，未进 git） | `dist/LexVox.app`（52 MB）、`dist/LexVox-0.1.1-macos-arm64.dmg`（49.52 MB）、`dist/LexVox-0.1.1-macos-arm64.zip`（48.06 MB）——**含内置中文模型全套，仅 ad-hoc 本地签名、未 Developer ID 公证** |
| macOS `v0.1.0` 旧产物（`dist/`，保留未覆盖） | `dist/LexVox-0.1.0-macos-arm64.dmg`（3.49 MB）、`dist/LexVox-0.1.0-macos-arm64.zip`（2.91 MB）——无内置模型旧版 |

## 4. 决策记录摘要（全文见 spec §16）

| # | 决策 | 定稿 |
|---|---|---|
| D1 | 混说 | 首版不支持句内中英混杂；兜底仅句边界切换 + 已登记专名别名纠错 |
| D2 | 触发键 | mac 默认 Fn + 备用键（Option+Space），Win 默认 Right Ctrl；首启键盘检测，不可用一键改键 |
| D3 | 模型驻留 | 单活动模型常驻，默认中文包；切换走校验→加载→冒烟→原子切换→卸载，失败回滚 |
| D4+D9 | 上屏 | 预览流式 + 逐句上屏、已上屏不回改；明示 640ms 步进体感 |
| D5 | 润色 | 不接大模型；仅规则润色 + 可选本地 hook（默认关）；法律条号还原中文数字，日常/金额/日期/案号保原貌 |
| D6 | GUI | egui 首版（G1 空壳中位 RSS 38.90 MB 达标） |
| D7 | 缓存 | 录音缓存默认关；自开后支持自定义目录与五维清理规则 |
| D8 | 时长 | 单次软上限 120 秒、默认自动续段，设置可改 |
| D10 | 模型分发 | 安装包内置默认中文全套零下载可用；其他模型走热拔插文件夹（用户目录有效模型 > 内置模型） |

## 5. 构建、打包与测试入口

在工作区根目录执行：

- 全量测试：`cargo test --workspace`（71 项全绿）
- 静态与 Windows 交叉检查：`cargo clippy --workspace --all-targets -- -D warnings`、`cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`
- macOS 打包（自动读 `Cargo.toml` 版本并嵌入校验 `tinyasr-zh`）：`./scripts/package-macos.sh`（支持 `LEXVOX_BUILTIN_MODEL_DIR=/path/to/tinyasr-zh` 或 `--model-dir` 覆盖；缺模型或校验和不符即失败退出）
- 同步法律词库：`python3 scripts/sync-legal-terms.py --commit 37352d1779674a19acf97bac227286ad1d35d42f`
- 干净环境文件音频冒烟：`HOME="$(mktemp -d)" dist/LexVox.app/Contents/MacOS/lexvox-app --audio-file <16k.wav> --auto-trigger --no-settings --simulated-hotkey --exit-after-done-ms 2500`
- V1 流式基准：`cargo run --release -p lexvox-asr --example bench_zh -- --threads 8 --low-cpu --repeats 5`

## 6. 未真机验证项全清单与下一步

未真机验证项（与 `docs/v5-release-report.md` §6 一致）：
1. macOS 授权态 `CGEventPost` 直键入 TextEdit（及合成 `Cmd+V` 粘贴恢复）；
2. macOS 密码框拦截行为（`IsSecureEventInputEnabled`）；
3. 真实物理 Fn / Option+Space 硬件按键拦截与首次键盘探测；
4. 真实人声麦克风长时测试（含 120s 续段、蓝牙麦克风与 §14.2 正式 CER 样本集）；
5. 登录重启触发 LaunchAgent 开机启动；
6. Windows 真机运行、安装与 Tier 2 性能采样（当前仅交叉编译检查通过，不声称 Windows 可用）。

下一步：负责人按 `docs/v5-release-report.md` §7 执行「醒后 5 分钟验收清单」补齐 macOS 真机硬件与权限闭环；后续对外分发前补齐 Apple Developer ID 签名公证、Windows 真机打包验收及 `tinyasr` 仓库 vendor 化。
